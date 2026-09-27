//! The text probes the two G4 nodes exchange through the Space's text
//! channel. They travel as ordinary channel messages, end-to-end encrypted
//! like any other; results only ever hold their numbers and counts, never
//! their text.

/// One probe message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Probe {
    /// The host's numbered ping, from 1.
    Ping(u32),
    /// The joiner's answer to the ping of the same number.
    Pong(u32),
    /// The host sent its last ping: the number of pings it sent.
    End(u32),
    /// The joiner saw the end: the number of distinct pings it answered.
    EndAck(u32),
    /// The host has checked the end acknowledgement; the joiner may stop.
    Done,
}

const PREFIX: &str = "g4 ";

impl Probe {
    #[must_use]
    pub fn text(self) -> String {
        match self {
            Self::Ping(number) => format!("{PREFIX}ping {number}"),
            Self::Pong(number) => format!("{PREFIX}pong {number}"),
            Self::End(count) => format!("{PREFIX}end {count}"),
            Self::EndAck(count) => format!("{PREFIX}end-ack {count}"),
            Self::Done => format!("{PREFIX}done"),
        }
    }

    /// The probe `text` carries, `None` for any other message.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let body = text.strip_prefix(PREFIX)?;
        if body == "done" {
            return Some(Self::Done);
        }
        let (kind, number) = body.split_once(' ')?;
        if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let number: u32 = number.parse().ok()?;
        match kind {
            "ping" if number > 0 => Some(Self::Ping(number)),
            "pong" if number > 0 => Some(Self::Pong(number)),
            "end" => Some(Self::End(number)),
            "end-ack" => Some(Self::EndAck(number)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Probe;

    #[test]
    fn g4_probe_text_round_trips() {
        for probe in [
            Probe::Ping(1),
            Probe::Pong(4_000),
            Probe::End(0),
            Probe::EndAck(17),
            Probe::Done,
        ] {
            assert_eq!(Probe::parse(&probe.text()), Some(probe));
        }
    }

    #[test]
    fn g4_probe_parse_ignores_other_messages() {
        for text in [
            "",
            "hello",
            "g4 ping",
            "g4 ping 0",
            "g4 ping -1",
            "g4 ping +2",
            "g4 ping 2 extra",
            "g4 pong 99999999999",
            "G4 ping 1",
            "g4 done ",
            "g4 wave 3",
        ] {
            assert_eq!(Probe::parse(text), None, "{text:?}");
        }
    }
}
