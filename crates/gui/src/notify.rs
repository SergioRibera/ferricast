//! System notifications through istmo-notifications, while the main
//! window is hidden: a sender waiting for Accept or Reject, and a cast
//! that failed. Settings · General can turn them off.

use std::sync::{Arc, OnceLock};

use ferricast::IncomingDecision;
use ferricast::prelude::*;
use istmo_notifications::{
    AckToken, Action, Category, Interruption, Notification, NotificationError,
    NotificationResponse, NotificationResponses, NotificationsClient, Response,
};
use uuid::Uuid;

use crate::services::Services;
use crate::state::{AppState, protocol_label};

const INCOMING: &str = "incoming:";
const FAILED: &str = "failed:";

const ACCEPT: &str = "accept";
const REJECT: &str = "reject";

/// What a click on a notification asks of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Click {
    /// The notification itself: bring the window up.
    Open,
    Answer {
        receiver_id: Uuid,
        accept: bool,
    },
}

impl Click {
    /// The click behind `response`; `None` for a dismissal or an action
    /// this app never sets.
    fn from_response(response: &NotificationResponse) -> Option<Self> {
        match response.kind() {
            Response::Open | Response::More => Some(Self::Open),
            Response::Action(action @ (ACCEPT | REJECT)) => {
                let receiver_id = response.id.as_str().strip_prefix(INCOMING)?.parse().ok()?;
                Some(Self::Answer {
                    receiver_id,
                    accept: action == ACCEPT,
                })
            }
            _ => None,
        }
    }
}

/// A notification call for the worker thread.
type Job = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// Run `job` on the notification thread. The Linux backend talks to
/// D-Bus with blocking calls, which panic on a tokio worker, so every
/// call goes through one plain thread, in order.
fn run(job: impl std::future::Future<Output = ()> + Send + 'static) {
    static JOBS: OnceLock<Option<std::sync::mpsc::Sender<Job>>> = OnceLock::new();
    let jobs = JOBS.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("ferricast-notify".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    futures_executor::block_on(job);
                }
            })
            .inspect_err(|err| tracing::warn!("notification thread: {err}"))
            .ok()
            .map(|_| tx)
    });
    if let Some(jobs) = jobs
        && jobs.send(Box::pin(job)).is_err()
    {
        tracing::warn!("notification thread gone; call dropped");
    }
}

/// The notification client, once per process; `None` without a backend.
fn client() -> Option<Arc<NotificationsClient>> {
    static CLIENT: OnceLock<Option<Arc<NotificationsClient>>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            NotificationsClient::acquire()
                .inspect_err(|err| tracing::warn!("notifications unavailable: {err}"))
                .ok()
                .map(Arc::new)
        })
        .clone()
}

/// Notify what `event` means for someone away from the window. Reads
/// `state` as it was before the event applied.
pub fn on_event(event: &ManagerEvent, state: &AppState) {
    match event {
        ManagerEvent::ReceiverIncoming {
            receiver_id,
            protocol,
            remote,
            confirm_within: Some(_),
        } if wanted(state) => {
            let sender = remote
                .name
                .clone()
                .unwrap_or_else(|| remote.addr.to_string());
            let body = format!("{} · {}", protocol_label(protocol), remote.addr);
            let id = *receiver_id;
            show(|| {
                Ok(Notification::new(
                    &format!("{INCOMING}{id}"),
                    format!("{sender} wants to cast"),
                )?
                .with_body(body)
                .with_category(Category::Call)
                .with_interruption(Interruption::High)
                .with_action(Action::button(ACCEPT, "Accept")?.background())
                .with_action(Action::button(REJECT, "Reject")?.background().destructive()))
            });
        }
        ManagerEvent::ReceiverStarted { receiver_id, .. }
        | ManagerEvent::ReceiverStopped { receiver_id }
        | ManagerEvent::ReceiverError { receiver_id, .. } => {
            cancel(format!("{INCOMING}{receiver_id}"));
        }
        ManagerEvent::StreamError { device_id, message } if wanted(state) => {
            let name = state
                .devices
                .get(device_id)
                .map_or_else(|| "a device".to_owned(), |d| state.display_name(d));
            let message = message.clone();
            let id = *device_id;
            show(|| {
                Ok(
                    Notification::new(&format!("{FAILED}{id}"), format!("Cast to {name} failed"))?
                        .with_body(message)
                        .with_category(Category::Error),
                )
            });
        }
        ManagerEvent::StreamStarted { device_id, .. } => cancel(format!("{FAILED}{device_id}")),
        _ => {}
    }
}

/// Whether the user wants notifications and nobody sees the window.
fn wanted(state: &AppState) -> bool {
    !state.main_visible
        && state
            .settings
            .as_ref()
            .is_none_or(|s| s.general.notifications)
}

/// What a click on the body of a notification brings up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnOpen {
    /// The main window, from the tray.
    MainWindow,
    /// Nothing: the ferricast service has no main window.
    Nothing,
}

/// Follow clicks on ferricast's notifications for the life of the app.
pub async fn follow_clicks(
    proxy: freya::prelude::LaunchHandle,
    services: Services,
    on_open: OnOpen,
) {
    let Ok(responses) = NotificationResponses::acquire() else {
        return;
    };
    let stream = responses.stream();
    while let Ok(response) = stream.recv_async().await {
        match Click::from_response(&response) {
            Some(Click::Answer {
                receiver_id,
                accept,
            }) => {
                let decision = if accept {
                    IncomingDecision::Accept
                } else {
                    IncomingDecision::Reject
                };
                services.answer_incoming(receiver_id, decision);
            }
            Some(Click::Open) if on_open == OnOpen::MainWindow => {
                let _ = proxy
                    .post_callback(|_| crate::tray::Tray::get().show_main_window())
                    .await;
            }
            Some(Click::Open) | None => {}
        }
        complete(response.ack);
    }
}

fn show(notification: impl FnOnce() -> std::result::Result<Notification, NotificationError>) {
    let Some(client) = client() else {
        return;
    };
    let notification = match notification() {
        Ok(notification) => notification,
        Err(err) => {
            tracing::warn!("notification not built: {err}");
            return;
        }
    };
    run(async move {
        if let Err(err) = client.show_checked(notification).await {
            tracing::warn!("notification not shown: {err}");
        }
    });
}

fn cancel(id: String) {
    let Some(client) = client() else {
        return;
    };
    run(async move {
        let Ok(id) = id.as_str().try_into() else {
            return;
        };
        // Gone already (dismissed, never shown) is fine.
        if let Err(err) = client.cancel(id).await {
            tracing::debug!("notification not withdrawn: {err}");
        }
    });
}

fn complete(ack: Option<AckToken>) {
    let (Some(client), Some(ack)) = (client(), ack) else {
        return;
    };
    run(async move {
        if let Err(err) = client.complete(ack).await {
            tracing::debug!("notification action not acknowledged: {err}");
        }
    });
}

#[cfg(test)]
mod tests {
    use istmo_notifications::{ActionId, NotificationId, ResponseAction};

    use super::*;

    fn response(id: &str, action: Option<&str>) -> NotificationResponse {
        NotificationResponse {
            id: NotificationId::try_from(id).unwrap(),
            action: action.map_or(ResponseAction::Open, |action| {
                ResponseAction::Button(ActionId::try_from(action).unwrap())
            }),
            reply: None,
            input_requested: false,
            user_data: None,
            url: None,
            launched_app: false,
            overflow_actions: Vec::new(),
            ack: None,
        }
    }

    #[test]
    fn clicks_map_to_what_they_ask() {
        let id = Uuid::new_v4();
        let incoming = format!("{INCOMING}{id}");
        assert_eq!(
            Click::from_response(&response(&incoming, Some(ACCEPT))),
            Some(Click::Answer {
                receiver_id: id,
                accept: true
            })
        );
        assert_eq!(
            Click::from_response(&response(&incoming, Some(REJECT))),
            Some(Click::Answer {
                receiver_id: id,
                accept: false
            })
        );
        assert_eq!(
            Click::from_response(&response("incoming:nope", Some(ACCEPT))),
            None
        );
        assert_eq!(
            Click::from_response(&response(&incoming, None)),
            Some(Click::Open)
        );
    }
}
