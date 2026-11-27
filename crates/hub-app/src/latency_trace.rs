//! The latency trace (MC3, 2026-09-28): this crate's part of a message's
//! path in the log the Hub desktop writes when `HUB_TRACE_LATENCY` is set --
//! an authored commit going out (`live.published`), a peer's admission
//! landing (`admit.committed`), each state invalidation (`inval.published`),
//! a read marker moving (`mark.read`) and delivery ticks rising
//! (`delivery.raise`). Every line is a `tracing` event at the `hub_latency`
//! target. With no subscriber listening, as whenever the variable is unset,
//! an event costs one level check and evaluates, formats and allocates
//! nothing; the helpers here only run while a line is written.

use std::{fmt, time::Instant};

use hub_core::room_scoped_operation::SignedRoomScopedOperation;

use crate::StateInvalidationScope;

/// The first four bytes of an id as eight hexadecimal digits: the start of
/// the desktop's own id encoding, so a line can be matched with the ids its
/// frontend shows.
pub(crate) struct Short<'a>(pub(crate) &'a [u8]);

impl fmt::Display for Short<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0.iter().take(4) {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
}

/// The short id of the first of `operations`, empty for none.
pub(crate) fn first_operation(operations: &[SignedRoomScopedOperation]) -> Short<'_> {
    let bytes: &[u8] = match operations.first() {
        Some(operation) => operation.unsigned.operation_id.as_bytes(),
        None => &[],
    };
    Short(bytes)
}

/// Microseconds since `started`, or 0 when nothing was timed.
pub(crate) fn micros_since(started: Option<Instant>) -> u64 {
    let Some(started) = started else {
        return 0;
    };
    u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// Whether a trace line is written now: true only while a subscriber takes
/// the `hub_latency` target, so an untraced run never reads the clock.
pub(crate) fn enabled() -> bool {
    tracing::enabled!(target: "hub_latency", tracing::Level::INFO)
}

/// A scope set in short form: each scope's kind, with the short id of what
/// it names.
pub(crate) struct Scopes<'a>(pub(crate) &'a [StateInvalidationScope]);

impl fmt::Display for Scopes<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, scope) in self.0.iter().enumerate() {
            if index > 0 {
                formatter.write_str(",")?;
            }
            match scope {
                StateInvalidationScope::AccountProjection => formatter.write_str("account")?,
                StateInvalidationScope::ProfilePhoto { account_id } => {
                    write!(formatter, "photo:{}", Short(account_id.as_bytes()))?;
                }
                StateInvalidationScope::DmHistory => formatter.write_str("dmHistory")?,
                StateInvalidationScope::DmHistoryShare { peer_account_id } => {
                    write!(
                        formatter,
                        "dmHistoryShare:{}",
                        Short(peer_account_id.as_bytes())
                    )?;
                }
                StateInvalidationScope::DmHistoryPeerReady {
                    device_id,
                    device_generation,
                } => {
                    write!(
                        formatter,
                        "dmPeer:{}@{}",
                        Short(device_id.as_bytes()),
                        device_generation
                    )?;
                }
                StateInvalidationScope::NetworkRoutes => formatter.write_str("routes")?,
                StateInvalidationScope::MessageClock => formatter.write_str("clock")?,
                StateInvalidationScope::Mirror => formatter.write_str("mirror")?,
                StateInvalidationScope::BackupBuddies => formatter.write_str("backup_buddies")?,
                StateInvalidationScope::ContactProfiles => {
                    formatter.write_str("contact_profiles")?
                }
                StateInvalidationScope::Conversation { peer_account_id } => {
                    write!(
                        formatter,
                        "conversation:{}",
                        Short(peer_account_id.as_bytes())
                    )?;
                }
                StateInvalidationScope::Activity => formatter.write_str("activity")?,
                StateInvalidationScope::Delivery { delivery_id, .. } => {
                    write!(formatter, "delivery:{}", Short(delivery_id.as_bytes()))?;
                }
                StateInvalidationScope::SpaceList => formatter.write_str("spaceList")?,
                StateInvalidationScope::SpacesDashboard => {
                    formatter.write_str("spacesDashboard")?
                }
                StateInvalidationScope::SpaceDashboard { room_id } => {
                    write!(formatter, "spaceDashboard:{}", Short(room_id.as_bytes()))?
                }
                StateInvalidationScope::Space { room_id } => {
                    write!(formatter, "space:{}", Short(room_id.as_bytes()))?;
                }
                StateInvalidationScope::SpaceMember { account_id, .. } => {
                    write!(formatter, "spaceMember:{}", Short(account_id.as_bytes()))?;
                }
                StateInvalidationScope::SpaceRoles { room_id } => {
                    write!(formatter, "spaceRoles:{}", Short(room_id.as_bytes()))?;
                }
                StateInvalidationScope::SpaceChannels { room_id } => {
                    write!(formatter, "spaceChannels:{}", Short(room_id.as_bytes()))?;
                }
                StateInvalidationScope::SpaceModeration { room_id } => {
                    write!(formatter, "spaceModeration:{}", Short(room_id.as_bytes()))?;
                }
                StateInvalidationScope::SpaceReports { room_id } => {
                    write!(formatter, "spaceReports:{}", Short(room_id.as_bytes()))?;
                }
                StateInvalidationScope::SpaceChannel { channel_id, .. } => {
                    write!(formatter, "spaceChannel:{}", Short(channel_id.as_bytes()))?;
                }
                StateInvalidationScope::SpaceChannelMention { channel_id, .. } => {
                    write!(formatter, "mention:{}", Short(channel_id.as_bytes()))?;
                }
                StateInvalidationScope::SpaceThreadActivity { thread, .. } => {
                    write!(formatter, "thread:{}", Short(thread.as_bytes()))?;
                }
                StateInvalidationScope::SpacePresence { room_id } => {
                    write!(formatter, "spacePresence:{}", Short(room_id.as_bytes()))?;
                }
                StateInvalidationScope::SpaceMemberProfile { account_id, .. } => {
                    write!(formatter, "memberCard:{}", Short(account_id.as_bytes()))?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use hub_core::ids::{RoomChannelId, RoomId};

    use super::*;

    #[test]
    fn short_ids_and_scopes_format_compactly() {
        assert_eq!(Short(&[0xab, 1, 0xff, 0x10, 9]).to_string(), "ab01ff10");
        assert_eq!(Short(&[0x0a]).to_string(), "0a");
        assert_eq!(first_operation(&[]).to_string(), "");
        let room_id = RoomId::from_bytes([0x12; RoomId::BYTE_LEN]);
        let channel_id = RoomChannelId::from_bytes([0x34; RoomChannelId::BYTE_LEN]);
        let scopes = [
            StateInvalidationScope::SpaceList,
            StateInvalidationScope::Space { room_id },
            StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            },
        ];
        assert_eq!(
            Scopes(&scopes).to_string(),
            "spaceList,space:12121212,spaceChannel:34343434"
        );
        assert_eq!(micros_since(None), 0);
    }
}
