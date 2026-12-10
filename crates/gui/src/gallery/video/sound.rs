//! A gallery video's sound: its audio track decoded on a thread of its
//! own and queued, a fraction of a second ahead, on the default output.
//! The picture's thread cues it, so both start, and start over, together.

use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::Duration;

use ferricast::decoder::{AacDecoder, OpusDecoder, PcmDecoder};
use ferricast::{
    AudioCodec, AudioDecoder, AudioDecoderConfig, AudioFrame, CodecResult, DecodedAudio,
};
use ferricast_demuxer::{AudioStream, Demuxer, Packet};

use crate::receiver_window::{StereoDownmix, default_output_channels, open_output};

/// Decoded buffers queued on the output (about 20 ms each).
const QUEUED: usize = 25;
/// How long the thread sleeps while the queue is full.
const POLL: Duration = Duration::from_millis(20);

/// What the picture's thread tells the sound.
enum Cue {
    /// The first picture is up: start playing.
    Play,
    /// The picture started over: so does the sound.
    Restart,
}

/// The sound of one video. Dropping it stops the sound.
pub(super) struct Sound {
    cues: Sender<Cue>,
}

impl Sound {
    /// Opens `path`'s audio track, ready to play on [`Self::play`].
    pub(super) fn start(path: PathBuf) -> Self {
        let (cues, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("gallery-sound".to_owned())
            .spawn(move || {
                if let Some(mut player) = Speaker::open(&path) {
                    player.run(&rx);
                }
            });
        if let Err(error) = spawned {
            tracing::debug!(%error, "gallery video: no thread for its sound");
        }
        Self { cues }
    }

    pub(super) fn play(&self) {
        let _ = self.cues.send(Cue::Play);
    }

    pub(super) fn restart(&self) {
        let _ = self.cues.send(Cue::Restart);
    }
}

/// The audio decoders gallery videos can carry.
enum Track {
    Aac(AacDecoder),
    Opus(OpusDecoder),
    Pcm(PcmDecoder),
}

impl Track {
    fn open(stream: &AudioStream) -> CodecResult<Option<Self>> {
        let config = AudioDecoderConfig {
            codec: stream.codec,
            sample_rate: stream.sample_rate,
            channels: stream.channels,
            extra_data: None,
            backend: ferricast::BackendSelection::default(),
        };
        Ok(match stream.codec {
            AudioCodec::Aac => Some(Self::Aac(configured(&config)?)),
            AudioCodec::Opus => Some(Self::Opus(configured(&config)?)),
            AudioCodec::Pcm => Some(Self::Pcm(configured(&config)?)),
            AudioCodec::AacEld | AudioCodec::Alac => None,
        })
    }

    fn decode(&mut self, frame: AudioFrame) -> CodecResult<Option<DecodedAudio>> {
        match self {
            Self::Aac(d) => d.decode(frame),
            Self::Opus(d) => d.decode(frame),
            Self::Pcm(d) => d.decode(frame),
        }
    }

    fn flush(&mut self) -> CodecResult<Vec<DecodedAudio>> {
        match self {
            Self::Aac(d) => d.flush(),
            Self::Opus(d) => d.flush(),
            Self::Pcm(d) => d.flush(),
        }
    }
}

fn configured<D: AudioDecoder + Default>(config: &AudioDecoderConfig) -> CodecResult<D> {
    let mut decoder = D::default();
    decoder.configure(config)?;
    Ok(decoder)
}

/// The sound thread: the file's audio track, its decoder and the output.
struct Speaker {
    demuxer: Demuxer,
    stream: AudioStream,
    track: Track,
    downmix: Option<StereoDownmix>,
    sink: rodio::Sink,
    /// Closes the output device when dropped.
    _output: rodio::OutputStream,
    /// The track was read to its end.
    drained: bool,
}

impl Speaker {
    /// Everything ready to play, paused; `None` (logged) for a file
    /// without a sound this can play.
    fn open(path: &std::path::Path) -> Option<Self> {
        let skip = |what: &str, error: &dyn std::fmt::Display| {
            tracing::debug!(path = %path.display(), %error, "gallery video: silent, {what}");
        };
        let file = File::open(path)
            .inspect_err(|e| skip("unreadable", e))
            .ok()?;
        let demuxer = Demuxer::from_reader(BufReader::new(file))
            .inspect_err(|e| skip("unreadable", e))
            .ok()?;
        let stream = demuxer.audio()?.clone();
        let track = match Track::open(&stream) {
            Ok(Some(track)) => track,
            Ok(None) => {
                skip("no decoder", &format_args!("{:?}", stream.codec));
                return None;
            }
            Err(error) => {
                skip("no decoder", &error);
                return None;
            }
        };
        let (output, handle) = open_output(Some(stream.sample_rate))
            .inspect_err(|e| skip("no output", e))
            .ok()?;
        let sink = rodio::Sink::try_new(&handle)
            .inspect_err(|e| skip("no output", e))
            .ok()?;
        sink.pause();
        let downmix = StereoDownmix::new(stream.channels)
            .filter(|_| stream.channels > default_output_channels());
        Some(Self {
            demuxer,
            stream,
            track,
            downmix,
            sink,
            _output: output,
            drained: false,
        })
    }

    /// Feeds the output until the picture's thread goes away.
    fn run(&mut self, cues: &Receiver<Cue>) {
        loop {
            let cue = if self.drained {
                // Nothing left to queue: wait for a restart or the end.
                match cues.recv() {
                    Ok(cue) => Some(cue),
                    Err(_) => break,
                }
            } else if self.sink.len() >= QUEUED {
                match cues.recv_timeout(POLL) {
                    Ok(cue) => Some(cue),
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match cues.try_recv() {
                    Ok(cue) => Some(cue),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => break,
                }
            };
            let fed = match cue {
                Some(Cue::Play) => {
                    self.sink.play();
                    Ok(())
                }
                Some(Cue::Restart) => self.restart(),
                None => self.feed(),
            };
            if let Err(error) = fed {
                tracing::debug!(%error, "gallery video: sound stopped");
                break;
            }
        }
        self.sink.stop();
    }

    /// Decodes the next packet onto the output.
    fn feed(&mut self) -> ferricast::Result<()> {
        match self.demuxer.next_packet()? {
            Some(Packet::Audio(frame)) => {
                if let Some(audio) = self.track.decode(frame)? {
                    self.queue(audio);
                }
            }
            Some(Packet::Video(_)) => {}
            None => {
                for audio in self.track.flush()? {
                    self.queue(audio);
                }
                self.drained = true;
            }
        }
        Ok(())
    }

    fn restart(&mut self) -> ferricast::Result<()> {
        self.sink.clear();
        self.sink.play();
        self.demuxer.rewind()?;
        if let Some(track) = Track::open(&self.stream)? {
            self.track = track;
        }
        self.drained = false;
        Ok(())
    }

    fn queue(&self, audio: DecodedAudio) {
        let (pcm, channels) = match &self.downmix {
            Some(downmix) => (downmix.apply(&audio.pcm), 2),
            None => (audio.pcm, audio.channels),
        };
        self.sink.append(rodio::buffer::SamplesBuffer::new(
            channels,
            audio.sample_rate,
            pcm,
        ));
    }
}
