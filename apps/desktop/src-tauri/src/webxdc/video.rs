//! Host playback is a closed message channel. No provider document, URL response,
//! cookies, page text or media bytes are delivered to the mini app.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub(super) enum Command {
    Connect {},
    Load { url: String },
    Play {},
    Pause {},
    Seek { position: f64 },
    Rate { rate: f64 },
    Close {},
}

impl Command {
    pub(super) fn valid(&self) -> bool {
        match self {
            // The trusted renderer validates the URL against the chat provider
            // parser before any network operation, including the wrapper probe.
            Self::Load { url } => !url.is_empty() && url.len() <= 2048,
            Self::Seek { position } => (0.0..=604_800.0).contains(position),
            Self::Rate { rate } => (0.25..=4.0).contains(rate),
            _ => true,
        }
    }
}

#[derive(Clone, Serialize)]
pub(super) struct Request {
    pub instance: String,
    pub session: String,
    pub id: u32,
    pub command: Command,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Phase {
    Ready,
    Playing,
    Paused,
    Ended,
    Blocked,
    Invalid,
    Unavailable,
    Denied,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Event {
    Ready {},
    State {
        id: u32,
        phase: Phase,
        position: f64,
        duration: f64,
        rate: f64,
        seekable: bool,
        adjustable: bool,
    },
}

impl Event {
    pub(super) fn script(&self) -> String {
        format!(
            "window.__webxdcVideo && window.__webxdcVideo({});",
            super::js::json_for_script(self)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_bounded_playback_commands_cross_the_bridge() {
        for bad in [
            r#"{"action":"load","url":"https://video.example/a.mp4","headers":{}}"#,
            r#"{"action":"fetch","url":"https://video.example/"}"#,
            r#"{"action":"seek","position":-1}"#,
            r#"{"action":"rate","rate":8}"#,
        ] {
            assert!(!serde_json::from_str::<Command>(bad).is_ok_and(|cmd| cmd.valid()));
        }
        assert!(Command::Seek { position: 3.5 }.valid());
    }
}
