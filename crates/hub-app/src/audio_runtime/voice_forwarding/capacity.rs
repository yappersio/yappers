//! How many listeners this device can feed as a forwarder (P-VOICE-FORWARDERS
//! section 3.2), and the step its voice state reports.
//!
//! A listener slot is priced at the worst case: the three loudest speakers
//! bundled into one datagram every 20 ms, about 251 kbit/s with every header.
//! A forwarder keeps the share of its upload a screen share's relay keeps,
//! less its own speech to every other forwarder:
//!
//! ```text
//! slots = min(12, floor((0.8 * upload - forwarders * 122 kbit/s) / 251 kbit/s))
//! ```
//!
//! A device that may not forward -- a phone, privacy mode, relaying turned
//! off -- reports 0, and so does one whose slots fall under
//! [`FORWARD_MIN_LISTENERS`]. Listeners reached over a relay spend the
//! device's voice relay budget.

use super::{FORWARD_MAX_LISTENERS, FORWARD_MIN_LISTENERS};

/// The upload a device's voice forwarding counts on until the media hub has
/// measured it (`UploadEstimate::admission_bps`). Lower than the screen-share
/// advisory estimate on purpose: a share starts every encoding at half its
/// target and climbs on measured delivery, but a forwarder takes on its
/// listeners at once, with no ramp, so an unmeasured device stays
/// conservative.
pub(crate) const VOICE_UNMEASURED_UPLOAD_BPS: u64 = 4_000_000;

/// The upload voice forwarding counts on: the hub's `measured` upload once it
/// has one, else [`VOICE_UNMEASURED_UPLOAD_BPS`].
pub(crate) fn voice_upload_bps(measured: Option<u64>) -> u64 {
    measured.unwrap_or(VOICE_UNMEASURED_UPLOAD_BPS)
}

/// What one listener slot costs a forwarder: three speakers' signed frames
/// bundled into one datagram 50 times a second.
pub(crate) const LISTENER_SLOT_BPS: u64 = 251_000;
/// What one copy of this device's own speech costs: a bundle of one frame.
pub(crate) const SPEAKER_COPY_BPS: u64 = 122_000;
/// The share of a device's upload its forwarding may take; the rest stays
/// for its own media and control.
const UPLOAD_SHARE_PERCENT: u64 = 80;
/// What one forwarder's listeners behind one relay server may take of the
/// relay's 2 MiB/s per client (`docs/operations/relay-deployment.md`),
/// sized when the limit was 1 MiB/s; not raised since.
pub(crate) const RELAY_VOICE_BUDGET_BPS: u64 = 3_000_000;
/// The relay's own framing over TLS and TCP, in percent of a slot.
const RELAY_OVERHEAD_PERCENT: u64 = 15;
/// The capacity steps a voice state reports.
pub(crate) const CAPACITY_STEPS: [u8; 6] = [0, 4, 6, 8, 10, 12];

/// Whether this device may forward at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ForwardingSettings {
    /// A desktop build; phones never forward.
    pub(crate) desktop: bool,
    /// Settings > Voice > "Help relay calls and streams", on by default.
    pub(crate) help_relay: bool,
    /// Privacy mode sends everything through relays: this device forwards
    /// for nobody.
    pub(crate) privacy_mode: bool,
}

impl ForwardingSettings {
    pub(crate) const fn may_forward(self) -> bool {
        self.desktop && self.help_relay && !self.privacy_mode
    }
}

/// How many listeners `upload_estimate_bps` of upload feeds while the call
/// has `forwarders` forwarders, at most [`FORWARD_MAX_LISTENERS`].
pub(crate) fn listener_slots(upload_estimate_bps: u64, forwarders: usize) -> u8 {
    let share = upload_estimate_bps.saturating_mul(UPLOAD_SHARE_PERCENT) / 100;
    let own_speech = SPEAKER_COPY_BPS.saturating_mul(forwarders as u64);
    let slots = share.saturating_sub(own_speech) / LISTENER_SLOT_BPS;
    u8::try_from(slots.min(u64::from(FORWARD_MAX_LISTENERS))).unwrap_or(FORWARD_MAX_LISTENERS)
}

/// The step a voice state reports for `slots`: the largest not above it, 0
/// under [`FORWARD_MIN_LISTENERS`].
pub(crate) fn capacity_step(slots: u8) -> u8 {
    if slots < FORWARD_MIN_LISTENERS {
        return 0;
    }
    CAPACITY_STEPS
        .iter()
        .copied()
        .filter(|step| *step <= slots)
        .max()
        .unwrap_or(0)
}

/// The capacity step this device reports now.
pub(crate) fn reported_capacity(
    settings: ForwardingSettings,
    upload_estimate_bps: u64,
    forwarders: usize,
) -> u8 {
    if !settings.may_forward() {
        return 0;
    }
    capacity_step(listener_slots(upload_estimate_bps, forwarders))
}

/// How many listeners a forwarder feeds over a relay within its voice relay
/// budget.
pub(crate) const fn relayed_slots() -> u8 {
    let per_listener = LISTENER_SLOT_BPS * (100 + RELAY_OVERHEAD_PERCENT) / 100;
    let slots = RELAY_VOICE_BUDGET_BPS / per_listener;
    if slots > FORWARD_MAX_LISTENERS as u64 {
        FORWARD_MAX_LISTENERS
    } else {
        slots as u8
    }
}

/// What forwarding takes of this device's upload now, and of its relay
/// budget, in bits a second: a slot for each of `listeners`, `relayed` of
/// them over a relay with its framing, and a copy of its own speech for
/// each of `own_copies` forwarders. A screen share's children get what is
/// left (P-VOICE-FORWARDERS section 3.12).
pub(crate) fn voice_reserve(listeners: usize, relayed: usize, own_copies: usize) -> (u64, u64) {
    let upload = LISTENER_SLOT_BPS
        .saturating_mul(listeners as u64)
        .saturating_add(SPEAKER_COPY_BPS.saturating_mul(own_copies as u64));
    let relay =
        (LISTENER_SLOT_BPS * (100 + RELAY_OVERHEAD_PERCENT) / 100).saturating_mul(relayed as u64);
    (upload, relay)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESKTOP: ForwardingSettings = ForwardingSettings {
        desktop: true,
        help_relay: true,
        privacy_mode: false,
    };

    #[test]
    fn slots_follow_the_formula_and_cap_at_twelve() {
        // The conservative 4 Mbit/s start: 3.2 Mbit/s, less two copies of
        // speech, feeds 11 listeners.
        assert_eq!(listener_slots(4_000_000, 2), 11);
        assert_eq!(capacity_step(11), 10);
        // Ten forwarders' speech takes 1.22 Mbit/s of it.
        assert_eq!(listener_slots(4_000_000, 10), 7);
        assert_eq!(capacity_step(7), 6);
        assert_eq!(listener_slots(100_000_000, 7), FORWARD_MAX_LISTENERS);
        assert_eq!(capacity_step(FORWARD_MAX_LISTENERS), 12);
        // Under four slots a device does not forward.
        assert_eq!(listener_slots(1_000_000, 2), 2);
        assert_eq!(capacity_step(3), 0);
        assert_eq!(listener_slots(0, 2), 0);
        assert_eq!(reported_capacity(DESKTOP, 1_000_000, 2), 0);
        assert_eq!(reported_capacity(DESKTOP, 4_000_000, 2), 10);
        assert!(CAPACITY_STEPS.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn an_unmeasured_device_counts_on_the_voice_upload_and_a_measured_one_on_its_measure() {
        assert_eq!(voice_upload_bps(None), VOICE_UNMEASURED_UPLOAD_BPS);
        assert_eq!(reported_capacity(DESKTOP, voice_upload_bps(None), 2), 10);
        assert_eq!(voice_upload_bps(Some(100_000_000)), 100_000_000);
        assert_eq!(
            reported_capacity(DESKTOP, voice_upload_bps(Some(100_000_000)), 2),
            12
        );
    }

    #[test]
    fn phones_privacy_mode_and_relaying_off_report_no_capacity() {
        for settings in [
            ForwardingSettings {
                desktop: false,
                ..DESKTOP
            },
            ForwardingSettings {
                help_relay: false,
                ..DESKTOP
            },
            ForwardingSettings {
                privacy_mode: true,
                ..DESKTOP
            },
        ] {
            assert!(!settings.may_forward());
            assert_eq!(reported_capacity(settings, 100_000_000, 2), 0);
        }
        assert!(DESKTOP.may_forward());
    }

    #[test]
    fn forwarding_reserves_its_upload_ahead_of_a_share() {
        assert_eq!(voice_reserve(0, 0, 0), (0, 0));
        // A listener's speech to three forwarders.
        assert_eq!(voice_reserve(0, 0, 3), (366_000, 0));
        // A forwarder of ten, two of them relayed, speaking to two others.
        assert_eq!(voice_reserve(10, 2, 2), (2_754_000, 577_300));
        assert_eq!(
            voice_reserve(usize::MAX, usize::MAX, usize::MAX).0,
            u64::MAX
        );
    }

    #[test]
    fn relayed_listeners_spend_the_voice_relay_budget() {
        // 3 Mbit/s over about 289 kbit/s a relayed slot.
        assert_eq!(relayed_slots(), 10);
    }
}
