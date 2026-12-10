//! Gallery videos: each one decoded and paced on a thread of its own, the
//! picture due now left in a shared slot the screen draws from, and its
//! sound, when the settings ask for it, played on another.
//!
//! A video holds the screen at least as long as a photo would: one
//! shorter than the slideshow interval plays again until the interval is
//! over, one longer plays to its end, up to [`CAP`].

mod sound;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ferricast::FerricastError;
use ferricast_player::{CapturedFrame, Clock, Due, Player};
use tokio::sync::{Notify, mpsc};

use super::luma::LumaMap;
use crate::receiver_window::{CpuFrame, FrameSlot, VideoFrame};

use sound::Sound;

/// The longest one video holds the screen while other items wait.
pub const CAP: Duration = Duration::from_mins(10);
/// How far behind its time a frame is still shown rather than dropped.
const MAX_LATENESS: Duration = Duration::from_millis(80);
/// How often, in the video's own time, the picture under the text is
/// measured again.
const MEASURE_EVERY_US: u64 = 3_000_000;

/// The picture a playback hands the screen.
#[derive(Default)]
pub struct Screen {
    slot: Mutex<FrameSlot>,
    fresh: Notify,
}

impl Screen {
    /// The newest picture, for the render callback.
    pub fn slot(&self) -> MutexGuard<'_, FrameSlot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for a picture newer than the last one waited for.
    pub async fn changed(&self) {
        self.fresh.notified().await;
    }

    fn show(&self, frame: CpuFrame) {
        self.slot().replace(VideoFrame::Cpu(frame));
        self.fresh.notify_one();
    }
}

/// How long a video may hold the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turn {
    /// The slideshow's interval: what a photo gets.
    pub interval: Duration,
    /// The only item of the gallery: it plays on and on.
    pub alone: bool,
}

/// What a video does when it reaches its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AtEnd {
    Again,
    Next,
}

impl Turn {
    /// At the end of the video, `played` after it first showed.
    fn at_end(self, played: Duration) -> AtEnd {
        if self.alone || played < self.interval {
            AtEnd::Again
        } else {
            AtEnd::Next
        }
    }

    /// Whether a video that has played for `played` is cut short.
    fn cut(self, played: Duration) -> bool {
        !self.alone && played >= CAP
    }
}

/// What a playback tells the slideshow.
#[derive(Debug)]
pub enum Event {
    /// The first picture is up, with how bright it is.
    Started(Option<LumaMap>),
    /// How bright the picture is now.
    Measured(LumaMap),
    /// Its turn is over.
    Finished,
}

/// One video playing. Dropping it stops the decoder and the sound.
pub struct Playback {
    clock: Arc<Clock>,
    screen: Arc<Screen>,
    events: mpsc::Receiver<Event>,
}

impl Playback {
    /// Starts playing `path`, with its sound when `sound`. A file that
    /// cannot play ends the event stream before [`Event::Started`].
    #[must_use]
    pub fn start(path: PathBuf, turn: Turn, sound: bool) -> Self {
        let clock = Arc::new(Clock::new(MAX_LATENESS));
        let screen = Arc::new(Screen::default());
        let (tx, events) = mpsc::channel(4);
        let decoder = Decoding {
            clock: clock.clone(),
            screen: screen.clone(),
            events: tx,
            turn,
        };
        let spawned = std::thread::Builder::new()
            .name("gallery-video".to_owned())
            .spawn(move || decoder.run(&path, sound));
        if let Err(error) = spawned {
            tracing::debug!(%error, "gallery video: no thread to decode on");
        }
        Self {
            clock,
            screen,
            events,
        }
    }

    /// Where the pictures land.
    #[must_use]
    pub fn screen(&self) -> Arc<Screen> {
        self.screen.clone()
    }

    /// The next event; `None` once the playback has ended or failed.
    pub async fn next(&mut self) -> Option<Event> {
        self.events.recv().await
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.clock.stop();
    }
}

/// The decoding thread's side of a [`Playback`].
struct Decoding {
    clock: Arc<Clock>,
    screen: Arc<Screen>,
    events: mpsc::Sender<Event>,
    turn: Turn,
}

impl Decoding {
    fn run(self, path: &std::path::Path, with_sound: bool) {
        let mut player = match Player::open(path) {
            Ok(player) => player,
            Err(error) => {
                tracing::debug!(path = %path.display(), %error, "gallery video: skipped");
                return;
            }
        };
        let sound = with_sound.then(|| Sound::start(path.to_path_buf()));
        // When the first picture showed, and the time of the last measured.
        let mut started: Option<Instant> = None;
        let mut measured: Option<u64> = None;
        loop {
            if started.is_some_and(|at| self.turn.cut(at.elapsed())) {
                self.finish();
                return;
            }
            let frame = match player.next_frame() {
                Ok(Some(frame)) => frame,
                Ok(None) => {
                    let Some(at) = started else {
                        tracing::debug!(path = %path.display(), "gallery video: no picture");
                        return;
                    };
                    if self.turn.at_end(at.elapsed()) == AtEnd::Next {
                        self.finish();
                        return;
                    }
                    if let Err(error) = player.rewind() {
                        tracing::debug!(path = %path.display(), %error, "gallery video: cannot play again");
                        self.finish();
                        return;
                    }
                    if let Some(sound) = &sound {
                        sound.restart();
                    }
                    measured = None;
                    continue;
                }
                Err(error) => {
                    tracing::debug!(path = %path.display(), %error, "gallery video: decoding stopped");
                    if started.is_some() {
                        self.finish();
                    }
                    return;
                }
            };
            let pts = frame.timestamp_us();
            match self.clock.wait_for(pts) {
                Due::Stopped => return,
                Due::Late => continue,
                Due::Show => {}
            }
            let frame = match cpu_frame(frame) {
                Ok(frame) => frame,
                Err(error) => {
                    tracing::debug!(path = %path.display(), %error, "gallery video: frame dropped");
                    continue;
                }
            };
            let due = measured.is_none_or(|at| pts < at || pts - at >= MEASURE_EVERY_US);
            let image = due.then(|| frame.to_image()).flatten();
            self.screen.show(frame);
            let luma = image.as_ref().and_then(LumaMap::of);
            if due {
                measured = Some(pts);
            }
            let event = match (started, luma) {
                (None, luma) => {
                    started = Some(Instant::now());
                    if let Some(sound) = &sound {
                        sound.play();
                    }
                    Event::Started(luma)
                }
                (Some(_), Some(luma)) => Event::Measured(luma),
                (Some(_), None) => continue,
            };
            if self.events.blocking_send(event).is_err() {
                return;
            }
        }
    }

    fn finish(&self) {
        let _ = self.events.blocking_send(Event::Finished);
    }
}

/// `frame` in CPU memory, as the screen's renderer takes it.
fn cpu_frame(frame: CapturedFrame) -> ferricast::Result<CpuFrame> {
    frame
        .into_cpu()
        .map_err(FerricastError::from)
        .and_then(CpuFrame::try_from)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_mins(1);

    #[test]
    fn a_short_video_plays_again_until_a_photo_would_have_changed() {
        let turn = Turn {
            interval: MINUTE,
            alone: false,
        };
        assert_eq!(turn.at_end(Duration::from_secs(12)), AtEnd::Again);
        assert_eq!(turn.at_end(MINUTE), AtEnd::Next);
    }

    #[test]
    fn a_long_video_plays_to_its_end_up_to_the_cap() {
        let turn = Turn {
            interval: MINUTE,
            alone: false,
        };
        assert_eq!(turn.at_end(4 * MINUTE), AtEnd::Next);
        assert!(!turn.cut(4 * MINUTE));
        assert!(turn.cut(CAP));
    }

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../demuxer/tests/fixtures")
            .join(name)
    }

    #[test]
    fn a_video_shows_its_pictures_then_hands_over() {
        let turn = Turn {
            interval: Duration::ZERO,
            alone: false,
        };
        let mut playback = Playback::start(fixture("h264.mp4"), turn, false);
        let Some(Event::Started(luma)) = playback.events.blocking_recv() else {
            panic!("the first picture comes first");
        };
        assert!(luma.is_some(), "the first picture is measured");
        let mut events = std::iter::from_fn(|| playback.events.blocking_recv());
        assert!(matches!(
            events.find(|e| matches!(e, Event::Finished)),
            Some(Event::Finished)
        ));
        assert!(
            playback.events.blocking_recv().is_none(),
            "the decoder is gone"
        );
        assert!(
            playback.screen().slot().frame().is_some(),
            "its last picture stays"
        );
    }

    #[test]
    fn a_file_that_is_no_video_ends_without_a_picture() {
        let mut playback = Playback::start(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"),
            Turn {
                interval: MINUTE,
                alone: true,
            },
            false,
        );
        assert!(playback.events.blocking_recv().is_none());
    }

    #[test]
    fn the_only_item_plays_on() {
        let turn = Turn {
            interval: MINUTE,
            alone: true,
        };
        assert_eq!(turn.at_end(3 * CAP), AtEnd::Again);
        assert!(!turn.cut(3 * CAP));
    }
}
