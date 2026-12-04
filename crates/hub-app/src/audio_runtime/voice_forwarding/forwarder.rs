//! The data plane of a large call inside one voice session
//! (P-VOICE-FORWARDERS sections 3.5 to 3.8), free of transport: what this
//! device signs and sends its forwarders, what it accepts from a bundle, and,
//! while it forwards, which speakers each listener gets and when.
//!
//! - **Signing.** Each frame this device encodes is signed once
//!   ([`ForwardingState::sign_own`]) and goes as a bundle of one to every
//!   forwarder it is linked to.
//! - **Accepting.** An entry from a link's own peer is that peer's speech,
//!   which the link itself authenticates. Any other entry is taken only from a
//!   forwarder, only for a live join the directory holds, and only once its
//!   signature verifies against that participant's device key: a forwarder
//!   can drop frames but never forge or change them.
//! - **Forwarding.** A forwarder ranks every speaker it hears directly
//!   ([`SpeakerSelection`]) and, [`BUNDLE_GATHER_MS`] after the first frame
//!   of a tick, sends each listener one bundle of the loudest speakers but
//!   itself, as many as its ladder step allows. A listener sent nothing for
//!   [`KEEPALIVE_MS`] gets an empty bundle.
//! - **Stalls.** A listener whose home forwarder sends nothing for
//!   [`HOME_STALL_MS`] tells the link manager, once, to move.

use std::collections::BTreeMap;

use hub_audio::{
    FLAG_DISCONTINUOUS, FLAG_FEC, MediaBinding, MediaDatagram, ReceiverReport, VoiceLinkId,
};

/// The media flags a bundle's frame carries: FEC and the discontinuity. Never RED: a frame
/// in a bundle is one plain Opus packet (redundancy is a direct call's, whose one link carries
/// no bundles), so a speaker's signed bit 3 (`hub_audio::FLAG_RED`) is kept as signed but
/// never makes a receiver parse the payload as RFC 2198.
const BUNDLE_MEDIA_FLAGS: u16 = FLAG_FEC | FLAG_DISCONTINUOUS;
use hub_core::{
    voice_bundle::{
        VOICE_BUNDLE_MAX_BYTES, VOICE_BUNDLE_MAX_ENTRIES, VoiceBundleEntry, VoiceFrameFlags,
        VoiceFrameOrigin, voice_bundle_len, voice_payload_digest,
    },
    voice_state::VoiceJoinId,
    wire::{AudioCodecProfile, WireVersion},
};
use hub_crypto::{CryptoError, verify_voice_frame_signature};

use super::{
    ladder::{LadderStep, LinkHealth, ListenerLadder},
    plan::{Directed, ForwardEvent, ForwardingPlan, LinkRole},
    selection::SpeakerSelection,
};
use crate::audio_runtime::voice_engine::{OwnFrame, VoiceSpeaker};

/// How long a forwarder gathers the frames of one tick into one bundle.
pub(crate) const BUNDLE_GATHER_MS: u64 = 4;
/// How long a listener goes without a bundle before it gets an empty one.
pub(crate) const KEEPALIVE_MS: u64 = 100;
/// How long a listener waits for anything from its home forwarder.
pub(crate) const HOME_STALL_MS: u64 = 300;

/// One listener this device forwards to.
struct Listening {
    speaker: VoiceSpeaker,
    deafened: bool,
    ladder: ListenerLadder,
    last_sent_ms: u64,
}

/// One large call's data plane in one voice session (see the module doc).
pub(crate) struct ForwardingState {
    plan: ForwardingPlan,
    selection: SpeakerSelection,
    listeners: BTreeMap<VoiceLinkId, Listening>,
    /// The latest frame of each speaker heard since the last flush.
    pending: BTreeMap<VoiceSpeaker, VoiceBundleEntry>,
    flush_at_ms: Option<u64>,
    /// When the home forwarder last sent anything, and whether its stall
    /// was told.
    home_heard_ms: u64,
    home_stall_told: bool,
}

impl ForwardingState {
    pub(crate) fn new(plan: ForwardingPlan, now_ms: u64) -> Self {
        let mut state = Self {
            plan: ForwardingPlan {
                local: plan.local.clone(),
                forwarding: false,
                roles: BTreeMap::new(),
                directory: BTreeMap::new(),
                events: plan.events.clone(),
            },
            selection: SpeakerSelection::default(),
            listeners: BTreeMap::new(),
            pending: BTreeMap::new(),
            flush_at_ms: None,
            home_heard_ms: now_ms,
            home_stall_told: false,
        };
        state.replace_plan(plan, now_ms);
        state
    }

    /// Takes a new plan; returns the speakers the directory no longer holds
    /// under the same join, which leave the selection here and the engine at
    /// the caller. A speaker that rejoined is gone too: its new join's frames
    /// start over at sequence 1, so its old receiver must not take them.
    pub(crate) fn replace_plan(&mut self, plan: ForwardingPlan, now_ms: u64) -> Vec<VoiceSpeaker> {
        let gone: Vec<VoiceSpeaker> = self
            .plan
            .directory
            .iter()
            .filter(|(join, entry)| {
                plan.directory
                    .get(join)
                    .is_none_or(|held| held.speaker != entry.speaker)
            })
            .map(|(_, entry)| entry.speaker)
            .collect();
        for speaker in &gone {
            self.selection.forget(*speaker);
            self.pending.remove(speaker);
        }
        // A speaker that lost Speak standing leaves the selection at once.
        for entry in plan.directory.values().filter(|entry| !entry.speaks) {
            self.selection.forget(entry.speaker);
            self.pending.remove(&entry.speaker);
        }
        let old_home = self.home();
        let mut listeners = BTreeMap::new();
        for (link, role) in &plan.roles {
            if let LinkRole::Listener { speaker, deafened } = role {
                let listening = match self.listeners.remove(link) {
                    Some(mut listening) => {
                        listening.speaker = *speaker;
                        listening.deafened = *deafened;
                        listening
                    }
                    None => Listening {
                        speaker: *speaker,
                        deafened: *deafened,
                        ladder: ListenerLadder::default(),
                        last_sent_ms: now_ms,
                    },
                };
                listeners.insert(*link, listening);
            }
        }
        self.listeners = listeners;
        self.plan = plan;
        if self.home() != old_home {
            self.home_heard_ms = now_ms;
            self.home_stall_told = false;
        }
        gone
    }

    /// What `link` is for in this call; `None` for a mesh link.
    pub(crate) fn role(&self, link: VoiceLinkId) -> Option<LinkRole> {
        self.plan.roles.get(&link).copied()
    }

    /// This device as a speaker.
    pub(crate) const fn local_speaker(&self) -> VoiceSpeaker {
        self.plan.local.speaker
    }

    /// Every forwarder this device sends its own frames to.
    pub(crate) fn forwarder_links(&self) -> Vec<VoiceLinkId> {
        self.plan
            .roles
            .iter()
            .filter(|(_, role)| matches!(role, LinkRole::Forwarder { .. }))
            .map(|(link, _)| *link)
            .collect()
    }

    /// Every listener this device forwards to.
    pub(crate) fn listener_links(&self) -> Vec<VoiceLinkId> {
        self.listeners.keys().copied().collect()
    }

    fn home(&self) -> Option<VoiceLinkId> {
        self.plan
            .roles
            .iter()
            .find(|(_, role)| matches!(role, LinkRole::Forwarder { home: true }))
            .map(|(link, _)| *link)
    }

    /// This device's own frame, signed once.
    pub(crate) fn sign_own(&self, own: &OwnFrame) -> Result<VoiceBundleEntry, CryptoError> {
        let local = &self.plan.local;
        let mut flags = VoiceFrameFlags::from_bits((own.flags & BUNDLE_MEDIA_FLAGS) as u8);
        if own.voiced {
            flags = flags | VoiceFrameFlags::VOICED;
        }
        let origin = VoiceFrameOrigin {
            version: WireVersion::new(),
            room_id: local.room_id,
            channel_id: local.channel_id,
            speaker_device_id: local.speaker.device_id,
            join_id: local.join_id,
            sequence: own.sequence,
            capture_timestamp_us: own.capture_timestamp_us,
            level: own.level,
            flags,
            codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
            payload_digest: voice_payload_digest(&own.payload),
        };
        let signature = local.device.sign_voice_frame(&origin)?;
        Ok(VoiceBundleEntry {
            flags,
            level: own.level,
            join_id: local.join_id,
            sequence: own.sequence,
            capture_timestamp_us: own.capture_timestamp_us,
            signature,
            payload: own.payload.clone(),
        })
    }

    /// Whose frame `entry`, arriving on `link` whose peer joined as
    /// `peer_join`, is, when this device takes it (see the module doc).
    pub(crate) fn accept(
        &self,
        link: VoiceLinkId,
        peer_join: VoiceJoinId,
        entry: &VoiceBundleEntry,
    ) -> Option<Directed> {
        let directed = *self.plan.directory.get(&entry.join_id)?;
        if entry.join_id == peer_join {
            return Some(directed);
        }
        if !matches!(self.role(link), Some(LinkRole::Forwarder { .. })) {
            return None;
        }
        let local = &self.plan.local;
        let origin = entry.origin(local.room_id, local.channel_id, directed.speaker.device_id);
        verify_voice_frame_signature(directed.signing_key, &origin, entry.signature)
            .ok()
            .map(|()| directed)
    }

    /// `speaker`'s frame `entry`, heard directly at `now_ms`, joins the
    /// forwarded tick; returns when the tick flushes.
    pub(crate) fn observe(
        &mut self,
        speaker: VoiceSpeaker,
        entry: VoiceBundleEntry,
        now_ms: u64,
    ) -> Option<u64> {
        if !self.plan.forwarding {
            return None;
        }
        let voiced = entry.flags.contains(VoiceFrameFlags::VOICED);
        self.selection.observe(speaker, entry.level, voiced, now_ms);
        self.pending.insert(speaker, entry);
        Some(
            *self
                .flush_at_ms
                .get_or_insert(now_ms.saturating_add(BUNDLE_GATHER_MS)),
        )
    }

    /// When the gathered tick flushes, if anything waits.
    pub(crate) const fn flush_at_ms(&self) -> Option<u64> {
        self.flush_at_ms
    }

    /// The bundles of the gathered tick, each listener's loudest speakers
    /// but itself, split where one datagram would not hold them.
    pub(crate) fn flush(&mut self, now_ms: u64) -> Vec<(VoiceLinkId, Vec<VoiceBundleEntry>)> {
        self.flush_at_ms = None;
        self.selection.update(now_ms);
        let pending = std::mem::take(&mut self.pending);
        let mut bundles = Vec::new();
        for (link, listening) in &mut self.listeners {
            if listening.deafened {
                continue;
            }
            let entries: Vec<VoiceBundleEntry> = self
                .selection
                .for_listener(listening.speaker, listening.ladder.speakers(), now_ms)
                .into_iter()
                .filter_map(|speaker| pending.get(&speaker).cloned())
                .collect();
            if entries.is_empty() {
                continue;
            }
            listening.last_sent_ms = now_ms;
            for bundle in pack(entries) {
                bundles.push((*link, bundle));
            }
        }
        bundles
    }

    /// The listeners sent nothing for [`KEEPALIVE_MS`], each due an empty
    /// bundle now.
    pub(crate) fn keepalives(&mut self, now_ms: u64) -> Vec<VoiceLinkId> {
        self.listeners
            .iter_mut()
            .filter(|(_, listening)| now_ms.saturating_sub(listening.last_sent_ms) >= KEEPALIVE_MS)
            .map(|(link, listening)| {
                listening.last_sent_ms = now_ms;
                *link
            })
            .collect()
    }

    /// Anything arrived on `link` at `now_ms`.
    pub(crate) fn heard_on(&mut self, link: VoiceLinkId, now_ms: u64) {
        if self.home() == Some(link) {
            self.home_heard_ms = now_ms;
            self.home_stall_told = false;
        }
    }

    /// Tells the link manager, once, that the home forwarder stalled.
    pub(crate) fn check_home(&mut self, now_ms: u64) {
        let Some(home) = self.home() else {
            return;
        };
        if !self.home_stall_told && now_ms.saturating_sub(self.home_heard_ms) >= HOME_STALL_MS {
            self.home_stall_told = true;
            let _ = self
                .plan
                .events
                .send(ForwardEvent::HomeStalled { link: home });
        }
    }

    /// Whether `link`'s peer takes its audio from this device: its reports
    /// are about forwarded speakers, for its ladder, not this device's
    /// encoder.
    pub(crate) fn is_listener(&self, link: VoiceLinkId) -> bool {
        self.listeners.contains_key(&link)
    }

    /// A listener's report on its bundles; a ladder step down to nothing
    /// tells the link manager it should move.
    pub(crate) fn listener_report(
        &mut self,
        link: VoiceLinkId,
        report: &ReceiverReport,
        now_ms: u64,
    ) {
        let Some(listening) = self.listeners.get_mut(&link) else {
            return;
        };
        if listening.ladder.report(LinkHealth::of(report), now_ms) == LadderStep::Rehome {
            let _ = self
                .plan
                .events
                .send(ForwardEvent::ListenerStruggling { link });
        }
    }
}

/// `entry` as the engine queues it: its speaker's sequence and capture time,
/// the media flags it carries.
pub(crate) fn entry_datagram(entry: &VoiceBundleEntry, binding: MediaBinding) -> MediaDatagram {
    MediaDatagram {
        binding,
        flags: u16::from(entry.flags.bits()) & BUNDLE_MEDIA_FLAGS,
        sequence: entry.sequence,
        capture_timestamp_us: entry.capture_timestamp_us,
        payload: entry.payload.clone(),
    }
}

/// `entries` in as few bundles as hold them.
fn pack(entries: Vec<VoiceBundleEntry>) -> Vec<Vec<VoiceBundleEntry>> {
    let mut bundles: Vec<Vec<VoiceBundleEntry>> = Vec::new();
    for entry in entries {
        let fits = bundles.last().is_some_and(|bundle| {
            bundle.len() < VOICE_BUNDLE_MAX_ENTRIES
                && voice_bundle_len(bundle) + entry.encoded_len() <= VOICE_BUNDLE_MAX_BYTES
        });
        match bundles.last_mut() {
            Some(bundle) if fits => bundle.push(entry),
            _ => bundles.push(vec![entry]),
        }
    }
    bundles
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hub_core::ids::{AccountId, RoomChannelId, RoomId};
    use hub_crypto::{DeviceKeyBundle, OsEntropy};
    use tokio::sync::mpsc;

    use super::*;
    use crate::audio_runtime::voice_forwarding::plan::LocalSpeech;

    struct Member {
        device: Arc<DeviceKeyBundle>,
        speaker: VoiceSpeaker,
        join_id: VoiceJoinId,
    }

    fn member(index: u8) -> Member {
        let device = Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap());
        Member {
            speaker: VoiceSpeaker {
                account_id: AccountId::from_bytes([index; 32]),
                device_id: device.device_id(),
            },
            device,
            join_id: VoiceJoinId::from_bytes([index; 16]),
        }
    }

    fn local(member: &Member) -> LocalSpeech {
        LocalSpeech {
            device: Arc::clone(&member.device),
            speaker: member.speaker,
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: RoomChannelId::from_bytes([2; 32]),
            join_id: member.join_id,
        }
    }

    fn directed(member: &Member) -> Directed {
        Directed {
            speaker: member.speaker,
            signing_key: member.device.signing_key().public_key(),
            speaks: true,
            heard: true,
        }
    }

    /// `me`'s plan in a call of `others`, with `roles`.
    fn plan_for(
        me: &Member,
        others: &[&Member],
        forwarding: bool,
        roles: &[(u64, LinkRole)],
    ) -> (ForwardingPlan, mpsc::UnboundedReceiver<ForwardEvent>) {
        let (events, received) = mpsc::unbounded_channel();
        let plan = ForwardingPlan {
            local: local(me),
            forwarding,
            roles: roles
                .iter()
                .map(|(link, role)| (VoiceLinkId::new(*link), *role))
                .collect(),
            directory: others
                .iter()
                .map(|other| (other.join_id, directed(other)))
                .collect(),
            events,
        };
        (plan, received)
    }

    /// `speaker`'s frame `sequence`, signed in its own state.
    fn signed(speaker: &Member, sequence: u64, level: u8) -> VoiceBundleEntry {
        let (plan, _) = plan_for(speaker, &[], false, &[]);
        let state = ForwardingState::new(plan, 0);
        state
            .sign_own(&OwnFrame {
                sequence,
                capture_timestamp_us: 1_000_000 + sequence * 20_000,
                flags: 0,
                level,
                voiced: true,
                payload: vec![0x5a; 60],
            })
            .unwrap()
    }

    #[test]
    fn a_forged_or_altered_entry_is_dropped_before_decode() {
        let (me, speaker, forwarder) = (member(1), member(2), member(3));
        let (plan, _) = plan_for(
            &me,
            &[&speaker, &forwarder],
            false,
            &[(7, LinkRole::Forwarder { home: true })],
        );
        let state = ForwardingState::new(plan, 0);
        let home = VoiceLinkId::new(7);
        let entry = signed(&speaker, 5, 20);
        assert_eq!(
            state.accept(home, forwarder.join_id, &entry),
            Some(directed(&speaker))
        );
        // A forwarder that changes the audio, the level or the sequence.
        let mut payload = entry.clone();
        payload.payload[0] ^= 1;
        let mut level = entry.clone();
        level.level = 0;
        let mut sequence = entry.clone();
        sequence.sequence += 1;
        // One that forges a speaker's frame with its own key.
        let mut forged = signed(&forwarder, 5, 20);
        forged.join_id = speaker.join_id;
        for altered in [payload, level, sequence, forged] {
            assert_eq!(state.accept(home, forwarder.join_id, &altered), None);
        }
        // A foreign entry is never taken from a link that is no forwarder.
        let (plan, _) = plan_for(&me, &[&speaker, &forwarder], false, &[]);
        let mesh = ForwardingState::new(plan, 0);
        assert_eq!(mesh.accept(home, forwarder.join_id, &entry), None);
        // A peer's own frame needs no signature: its link authenticates it.
        let mut own = signed(&forwarder, 9, 20);
        own.signature = hub_core::wire::Ed25519Signature::from_bytes([7; 64]);
        assert_eq!(
            state.accept(home, forwarder.join_id, &own),
            Some(directed(&forwarder))
        );
    }

    #[test]
    fn an_entry_from_a_stale_join_is_dropped() {
        let (me, speaker, forwarder) = (member(1), member(2), member(3));
        let entry = signed(&speaker, 5, 20);
        // The speaker joined again: its old join is no longer live.
        let rejoined = Member {
            join_id: VoiceJoinId::from_bytes([0x70; 16]),
            ..speaker
        };
        let (plan, _) = plan_for(
            &me,
            &[&rejoined, &forwarder],
            false,
            &[(7, LinkRole::Forwarder { home: true })],
        );
        let state = ForwardingState::new(plan, 0);
        assert_eq!(
            state.accept(VoiceLinkId::new(7), forwarder.join_id, &entry),
            None
        );
    }

    #[test]
    fn a_forwarder_sends_each_listener_the_loudest_but_itself_after_the_gather() {
        let me = member(1);
        let speakers: Vec<Member> = (2..=6).map(member).collect();
        let others: Vec<&Member> = speakers.iter().collect();
        let listener = speakers[0].speaker;
        let roles = [
            (
                10,
                LinkRole::Listener {
                    speaker: listener,
                    deafened: false,
                },
            ),
            (
                11,
                LinkRole::Listener {
                    speaker: speakers[4].speaker,
                    deafened: true,
                },
            ),
            (12, LinkRole::Passive),
        ];
        let (plan, _) = plan_for(&me, &others, true, &roles);
        let mut state = ForwardingState::new(plan, 0);
        // Speakers 2..6 from loudest to quietest; the listener is the loudest.
        for (index, speaker) in speakers.iter().enumerate() {
            let level = 10 + 10 * index as u8;
            let flush = state.observe(speaker.speaker, signed(speaker, 1, level), 100);
            assert_eq!(flush, Some(104));
        }
        assert_eq!(state.flush_at_ms(), Some(104));
        let bundles = state.flush(104);
        assert_eq!(bundles.len(), 1, "the deafened listener gets nothing");
        let (link, entries) = &bundles[0];
        assert_eq!(*link, VoiceLinkId::new(10));
        let joins: Vec<VoiceJoinId> = entries.iter().map(|entry| entry.join_id).collect();
        assert_eq!(
            joins,
            [
                speakers[1].join_id,
                speakers[2].join_id,
                speakers[3].join_id
            ]
        );
        assert_eq!(state.flush_at_ms(), None);
        // The deafened listener got nothing since the plan came, the other
        // nothing since its bundle: each is due a keepalive in turn.
        assert_eq!(state.keepalives(150), [VoiceLinkId::new(11)]);
        assert_eq!(state.keepalives(204), [VoiceLinkId::new(10)]);
        assert!(state.is_listener(VoiceLinkId::new(10)));
        assert!(!state.is_listener(VoiceLinkId::new(12)));
    }

    #[tokio::test]
    async fn a_silent_home_is_told_once() {
        let (me, forwarder) = (member(1), member(2));
        let (plan, mut events) = plan_for(
            &me,
            &[&forwarder],
            false,
            &[(7, LinkRole::Forwarder { home: true })],
        );
        let mut state = ForwardingState::new(plan, 0);
        state.check_home(299);
        state.heard_on(VoiceLinkId::new(7), 200);
        state.check_home(499);
        assert!(events.try_recv().is_err());
        state.check_home(500);
        state.check_home(900);
        assert_eq!(
            events.recv().await,
            Some(ForwardEvent::HomeStalled {
                link: VoiceLinkId::new(7)
            })
        );
        assert!(events.try_recv().is_err(), "told once");
    }

    /// Review N2: a bundle's frame never reaches NetEq as RED, whatever bits its speaker
    /// signed; FEC and the discontinuity pass.
    #[test]
    fn a_bundle_frame_never_plays_as_red() {
        let speaker = member(2);
        let entry = VoiceBundleEntry {
            flags: VoiceFrameFlags::from_bits(0b1111),
            ..signed(&speaker, 1, 20)
        };
        let binding = MediaBinding {
            session_id: [3; 16],
            transport_epoch: 1,
        };
        assert_eq!(
            entry_datagram(&entry, binding).flags,
            hub_audio::FLAG_FEC | hub_audio::FLAG_DISCONTINUOUS
        );
    }

    #[test]
    fn bundles_split_where_one_datagram_would_not_hold_them() {
        let speaker = member(2);
        let large = |first: u8| VoiceBundleEntry {
            join_id: VoiceJoinId::from_bytes([first; 16]),
            payload: vec![1; 400],
            ..signed(&speaker, 1, 20)
        };
        let bundles = pack(vec![large(1), large(2), large(3)]);
        assert_eq!(bundles.iter().map(Vec::len).collect::<Vec<_>>(), [2, 1]);
        assert!(
            bundles
                .iter()
                .all(|bundle| voice_bundle_len(bundle) <= VOICE_BUNDLE_MAX_BYTES)
        );
    }
}
