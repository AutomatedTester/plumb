//! Settling: waiting for the probe's idle signal, never for a timer.

use std::time::Duration;

use plumb_browser::BrowserSession;
use plumb_protocol::protocol::{Error, LogLevel};

use crate::ActResult;

/// Which idle signal ends the wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettleFrom {
    /// After an input. The probe reports `busy` with reason `input` for
    /// every input it sees, so an `idle` that arrives before that busy was
    /// sent before the input landed and is ignored.
    Input,
    /// After a page load. The fresh probe's first `idle` ends the wait.
    Load,
}

/// What the app reported while it settled.
#[derive(Debug, Clone, PartialEq)]
pub struct Settled {
    /// The tree version the probe reported with its idle signal.
    pub version: u64,
    /// Log lines the probe sent on the way.
    pub logs: Vec<(LogLevel, String)>,
}

/// Reads probe messages until the app is idle. If it is still busy at the
/// ceiling, fails with `not_idle` naming what was pending.
pub async fn settle(
    _browser: &dyn BrowserSession,
    _from: SettleFrom,
    _ceiling: Duration,
) -> ActResult<Settled> {
    Err(plumb_protocol::tool::ToolError::NotImplemented("settle").into())
}

/// The error for an app that never went idle.
#[allow(dead_code)]
fn not_idle(_ceiling: Duration, _pending: &[String]) -> Error {
    Error::from(plumb_protocol::tool::ToolError::NotImplemented("settle"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{page, FakePage};
    use plumb_protocol::protocol::{ErrorKind, Method, ProbeMessage};

    fn page_saying(messages: Vec<ProbeMessage>) -> FakePage {
        let p = FakePage::new(page(vec![]));
        p.state.lock().unwrap().messages.extend(messages);
        p
    }

    fn busy(reasons: &[&str]) -> ProbeMessage {
        ProbeMessage::Busy {
            reasons: reasons.iter().map(|r| r.to_string()).collect(),
        }
    }

    const SHORT: Duration = Duration::from_millis(50);

    #[tokio::test]
    async fn after_input_it_ends_on_idle_following_the_input_busy() {
        let p = page_saying(vec![
            busy(&["input"]),
            busy(&["fetch GET /api/orders"]),
            ProbeMessage::Idle { version: 7 },
        ]);
        let s = settle(&p, SettleFrom::Input, SHORT).await.unwrap();
        assert_eq!(s.version, 7);
    }

    #[tokio::test]
    async fn an_idle_from_before_the_input_is_ignored() {
        let p = page_saying(vec![
            ProbeMessage::Idle { version: 3 },
            busy(&["input"]),
            ProbeMessage::Idle { version: 4 },
        ]);
        let s = settle(&p, SettleFrom::Input, SHORT).await.unwrap();
        assert_eq!(s.version, 4);
    }

    #[tokio::test]
    async fn after_a_load_the_first_idle_ends_the_wait() {
        let p = page_saying(vec![ProbeMessage::Idle { version: 1 }]);
        let s = settle(&p, SettleFrom::Load, SHORT).await.unwrap();
        assert_eq!(s.version, 1);
    }

    #[tokio::test]
    async fn logs_on_the_way_are_kept() {
        let p = page_saying(vec![
            busy(&["input"]),
            ProbeMessage::Log {
                level: LogLevel::Warn,
                text: "slow".into(),
            },
            ProbeMessage::Idle { version: 2 },
        ]);
        let s = settle(&p, SettleFrom::Input, SHORT).await.unwrap();
        assert_eq!(s.logs, vec![(LogLevel::Warn, "slow".to_string())]);
    }

    #[tokio::test]
    async fn still_busy_at_the_ceiling_is_not_idle_naming_what_is_pending() {
        let p = page_saying(vec![
            busy(&["input"]),
            busy(&["fetch GET /api/orders", "timer 300ms"]),
        ]);
        let err = settle(&p, SettleFrom::Input, SHORT).await.unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotIdle);
        assert!(
            err.message.contains("fetch GET /api/orders"),
            "{}",
            err.message
        );
        assert!(err.message.contains("timer 300ms"), "{}", err.message);
        assert!(err.message.contains("50ms"), "{}", err.message);
        assert_eq!(err.data.next[0].method, Method::TreeGet);
    }

    #[tokio::test]
    async fn a_silent_probe_is_not_idle_and_says_so() {
        let p = page_saying(vec![]);
        let err = settle(&p, SettleFrom::Input, SHORT).await.unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotIdle);
        assert!(err.message.contains("no signal"), "{}", err.message);
    }
}
