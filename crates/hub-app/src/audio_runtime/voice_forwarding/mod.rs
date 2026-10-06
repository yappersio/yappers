//! P-VOICE-FORWARDERS (`docs/design/proposals/P-VOICE-FORWARDERS.md`): the
//! rules of a large voice call. Callers pass the participants' signed voice
//! states as [`CallMember`]s and their own monotonic milliseconds; every rule
//! is a function of those, so every participant that holds the same states
//! decides the same.
//!
//! - [`election`]: the call's mode (mesh or forwarders), who forwards, and
//!   who may join;
//! - [`selection`]: the loudest speakers a forwarder sends each listener;
//! - [`ladder`]: how many of them a struggling listener gets;
//! - [`capacity`]: how many listeners this device can feed, the step its
//!   voice state reports;
//! - [`plan`]: what the link manager tells the voice session;
//! - [`forwarder`]: the voice session's data plane in a large call.

pub(crate) mod capacity;
pub(crate) mod election;
pub(crate) mod forwarder;
pub(crate) mod ladder;
pub(crate) mod plan;
pub(crate) mod selection;

use hub_core::voice_state::{SignedVoiceState, VoiceFeatures};

use super::voice_engine::VoiceSpeaker;

/// Most participants of one voice call (Signal's limit, ADR 0058).
pub(crate) const VOICE_CALL_MAX_PARTICIPANTS: usize = 75;
/// Most participants of a call that stays a mesh; one more switches it to
/// forwarders.
pub(crate) const VOICE_MESH_MAX: usize = 10;
/// A call in forwarder mode returns to a mesh once it has held at most this
/// many participants for [`VOICE_MESH_RETURN_HOLD_MS`].
pub(crate) const VOICE_MESH_RETURN: usize = 8;
pub(crate) const VOICE_MESH_RETURN_HOLD_MS: u64 = 60_000;
/// Most listeners one forwarder feeds.
pub(crate) const FORWARD_MAX_LISTENERS: u8 = 12;
/// The fewest listeners a device must be able to feed to forward.
pub(crate) const FORWARD_MIN_LISTENERS: u8 = 4;
/// Most forwarders of one call: a speaker sends one copy to each.
pub(crate) const FORWARD_MAX: usize = 10;
/// The loudest speakers a forwarder sends each listener.
pub(crate) const VOICE_FORWARD_SPEAKERS: usize = 3;

/// One participant of a call as its latest signed voice state shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CallMember {
    pub(crate) speaker: VoiceSpeaker,
    pub(crate) features: VoiceFeatures,
    /// The capacity step it reports, 0 when it never forwards.
    pub(crate) capacity: u8,
    /// It claims to forward now.
    pub(crate) forwarding: bool,
    /// When its join began, by its own clock; the creation time of its
    /// state when it does not say.
    pub(crate) joined_at_ms: u64,
}

impl CallMember {
    /// The member a live state shows.
    pub(crate) fn of(state: &SignedVoiceState) -> Self {
        let unsigned = &state.unsigned;
        Self {
            speaker: VoiceSpeaker {
                account_id: unsigned.account_id,
                device_id: unsigned.device_id,
            },
            features: unsigned.ext.features(),
            capacity: unsigned.ext.capacity().min(FORWARD_MAX_LISTENERS),
            forwarding: unsigned.ext.is_forwarding(),
            joined_at_ms: unsigned.ext.joined_at_ms.unwrap_or(unsigned.created_at_ms),
        }
    }

    /// Whether its build takes forwarded audio.
    pub(crate) const fn takes_forwarded_audio(&self) -> bool {
        self.features.contains(VoiceFeatures::FORWARDED_RECEIVE)
    }

    /// Whether it may forward: its build takes forwarded audio and it can
    /// feed enough listeners.
    pub(crate) const fn is_eligible(&self) -> bool {
        self.takes_forwarded_audio() && self.capacity >= FORWARD_MIN_LISTENERS
    }
}
