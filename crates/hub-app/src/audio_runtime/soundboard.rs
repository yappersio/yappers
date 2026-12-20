//! Soundboard plays in a call (2026-11-18 design, sections 1.3, 1.4, 2.6
//! and 4.4 to 4.6): the sender-signed play control and what a voice session
//! does with it, free of transport.
//!
//! - **Sending.** A play needs a pack every participant can resolve (the
//!   default pack, or in a Space call that Space's pack), and in a Space
//!   `USE_SOUNDBOARD` with voice standing. The sender's bucket
//!   ([`SOUNDBOARD_BURST`] plays, one back every [`SOUNDBOARD_REFILL_MS`]) is
//!   spent before the play is signed, and the sender starts the clip on its
//!   own player at once.
//! - **Receiving** ([`Soundboard::admit`]), in this order, each failure
//!   dropped and counted: shape; the session's own scope; the sender's own
//!   device (already played, so dropped uncounted); freshness; the origin
//!   signature by the device its account's current manifest names (a
//!   DIRECT call's peer device); standing; a sequence above the highest
//!   held for the sender's run; the sender's bucket here; and a sound the
//!   pack holds. A forwarder relays only a play it admitted.
//! - **Playing.** An admitted clip plays from the decoded-clip cache
//!   ([`SoundboardClips`]); one not there is dropped as missing, and its
//!   clip is asked for once per session, in the background.
//! - **Personal sounds** ("My sounds", [`hub_core::personal_sounds`]) play
//!   in any call, a Space's only where it allows them. The play carries its
//!   clip by content; a listener without the clip still announces the play
//!   (`pending`, so the chip says it is downloading) and asks for it by hash
//!   from the sender's devices, every play again until it arrives
//!   ([`SoundboardClips::want_personal`], [`PersonalClipOutcome`]).
//!
//! Everything a session keeps is per call participant: the buckets and
//! runs of the senders it heard, never anything per Space member.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    ops::RangeInclusive,
    sync::{Arc, Mutex, PoisonError},
};

use hub_audio::{FRAME_SAMPLES_PER_CHANNEL, SoundClip, SoundPlayer};
use hub_core::{
    ids::{AccountId, AudioSessionId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    limits::ALLOWED_CLOCK_SKEW_MS,
    personal_sounds::PersonalSoundPlayRef,
    soundboard::{
        SoundPackRef, SoundRef, SoundboardPlay, SoundboardPlayExt, SoundboardPlayUnsigned,
        SoundboardRunId, SoundboardScope,
    },
    wire::{Ed25519PublicKey, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, verify_soundboard_play_signature};
use tokio::sync::{Notify, broadcast, oneshot};

use super::voice_engine::VoiceSpeaker;

/// Plays one sender may make at once, here and at every listener.
pub(crate) const SOUNDBOARD_BURST: u32 = 3;
/// How long one spent play takes to come back.
pub(crate) const SOUNDBOARD_REFILL_MS: u64 = 2_000;
/// The oldest play a listener still plays.
pub(crate) const SOUNDBOARD_MAX_AGE_MS: u64 = 5_000;
/// The default pack's sound ids, stable across builds.
pub const DEFAULT_SOUND_IDS: RangeInclusive<u16> = 1..=14;
/// The most decoded clips the app keeps.
const DECODED_CLIPS: usize = 64;
/// The most clips waiting to be fetched or decoded.
const WANTED_CLIPS: usize = 16;
/// How many play events wait for a slow reader before the oldest go.
pub(super) const PLAYED_EVENTS: usize = 32;
/// How long a run's highest sequence is kept after its last play: past it,
/// every play of the run is stale anyway.
const RUN_MEMORY_MS: u64 = ALLOWED_CLOCK_SKEW_MS + SOUNDBOARD_MAX_AGE_MS;

/// Whose clip plays: a remote participant's device, this device's own play,
/// or a preview only this device hears.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum SoundSender {
    Speaker(VoiceSpeaker),
    LocalSender,
    LocalPreview,
}

/// Why a play this device asked for did not go out to the call.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SoundboardPlayError {
    /// The sender's plays are spent; the next comes back in `retry_after_ms`.
    #[error("soundboard plays are spent; the next one is in {retry_after_ms} ms")]
    RateLimited { retry_after_ms: u64 },
    /// Nobody else is linked: the sound played on this device only.
    #[error("nobody else is in the call; the sound played here only")]
    Alone,
    /// The local account lacks `USE_SOUNDBOARD` or voice standing here.
    #[error("the local account may not play sounds in this call")]
    NotPermitted,
    /// The pack is not one every participant of this call resolves.
    #[error("the sound's pack is not available to everyone in this call")]
    PackUnavailable,
    /// The sound is not in its pack, or its clip is not on this device.
    #[error("the sound is not available on this device")]
    ClipUnavailable,
    /// The call ended, or this device cannot play now.
    #[error("the call cannot play sounds now")]
    Unavailable,
}

/// How a session's plays went, readable from its media handle.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SoundboardCounters {
    /// Plays this device sent.
    pub played: u64,
    /// Plays from others this device played.
    pub heard: u64,
    /// Plays admitted while the soundboard or their sender was muted here.
    pub dropped_muted: u64,
    /// Plays admitted whose clip this device does not have.
    pub dropped_missing: u64,
    /// Plays over a sender's bucket, this device's own included.
    pub rate_limited: u64,
    /// Plays refused as malformed, foreign, stale, forged, replayed or
    /// naming a sound the pack does not hold.
    pub dropped_invalid: u64,
}

/// One play this device sent or heard, for the call's sound chip.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SoundboardPlayed {
    pub sender_account_id: AccountId,
    pub pack: SoundPackRef,
    pub sound: SoundRef,
    /// A personal sound's reference: its name, emoji and clip.
    pub personal: Option<PersonalSoundPlayRef>,
    /// This device sent it.
    pub local: bool,
    /// The local soundboard or the sender is muted here.
    pub muted: bool,
    /// A personal sound whose clip this device is fetching: it did not play.
    pub pending: bool,
}

/// How a personal clip asked for by hash ended ([`SoundboardClips::want_personal`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PersonalClipOutcome {
    /// The clip is here and decoded: the next play of it plays at once.
    Fetched { hash: [u8; 32] },
    /// No device that holds it answered in time; the next play asks again.
    Unreachable { hash: [u8; 32] },
}

/// A personal clip a call asked for: its hash and length, whose library it is in, and the
/// Space the play came from (whose connected members may hold it too).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PersonalClipWant {
    pub(crate) hash: [u8; 32],
    pub(crate) bytes: u32,
    pub(crate) owner: AccountId,
    pub(crate) room_id: Option<RoomId>,
}

/// What the media handle asks of its voice session.
pub(crate) enum SoundboardRequest {
    Play {
        pack: SoundPackRef,
        sound: SoundRef,
        /// A personal sound's reference, with the personal pack.
        personal: Option<PersonalSoundPlayRef>,
        reply: oneshot::Sender<Result<(), SoundboardPlayError>>,
    },
    Preview {
        clip: Arc<SoundClip>,
    },
    /// Stops this device's preview; a play of the call goes on.
    StopPreview,
}

/// What a session reads of the call's authority for its plays: a Space's
/// manifests, roles and pack. A DIRECT call reads none of it.
pub(crate) trait SoundboardAuthority: Send + Sync {
    /// The signing key `account_id`'s current manifest names for
    /// `device_id` at `generation`.
    fn device_key(
        &self,
        room_id: RoomId,
        account_id: AccountId,
        device_id: DeviceId,
        generation: u32,
    ) -> Option<Ed25519PublicKey>;
    /// `account_id` is a member with `USE_SOUNDBOARD` and voice standing in
    /// `channel_id` now.
    fn may_play(&self, room_id: RoomId, channel_id: RoomChannelId, account_id: AccountId) -> bool;
    /// The local account blocked `account_id`: its plays are still relayed,
    /// so the block shows nowhere, but never play here.
    fn blocked(&self, account_id: AccountId) -> bool;
    /// The blob hash of `sound_id`'s clip, when it is in `room_id`'s
    /// playable pack.
    fn playable_clip(&self, room_id: RoomId, sound_id: RoomOperationId) -> Option<[u8; 32]>;
    /// Whether `room_id` lets its members play their personal sounds ("My sounds"); a Space
    /// allows them unless it turned them off.
    fn personal_sounds_allowed(&self, _room_id: RoomId) -> bool {
        true
    }
}

/// A DIRECT call's authority: its plays are checked against the link's
/// authenticated peer, never against a Space.
struct DirectCall;

impl SoundboardAuthority for DirectCall {
    fn device_key(&self, _: RoomId, _: AccountId, _: DeviceId, _: u32) -> Option<Ed25519PublicKey> {
        None
    }

    fn may_play(&self, _: RoomId, _: RoomChannelId, _: AccountId) -> bool {
        false
    }

    fn blocked(&self, _: AccountId) -> bool {
        false
    }

    fn playable_clip(&self, _: RoomId, _: RoomOperationId) -> Option<[u8; 32]> {
        None
    }
}

/// The app's soundboard clips: the default pack the host registers, the
/// decoded Space clips (at most [`DECODED_CLIPS`], the least used going
/// first) and the Space clips a session asked for.
pub(crate) struct SoundboardClips {
    defaults: Mutex<BTreeMap<u16, Arc<SoundClip>>>,
    decoded: Mutex<DecodedClips>,
    /// Space clips to fetch or decode, at most [`WANTED_CLIPS`].
    pub(super) wanted: Mutex<VecDeque<(RoomId, RoomOperationId)>>,
    wanted_changed: Notify,
    /// Personal clips to load or fetch by hash, at most [`WANTED_CLIPS`].
    personal_wanted: Mutex<VecDeque<PersonalClipWant>>,
    personal_changed: Notify,
    /// How each personal clip asked for ended, for the call's chip.
    personal_outcomes: broadcast::Sender<PersonalClipOutcome>,
}

impl Default for SoundboardClips {
    fn default() -> Self {
        Self {
            defaults: Mutex::default(),
            decoded: Mutex::default(),
            wanted: Mutex::default(),
            wanted_changed: Notify::new(),
            personal_wanted: Mutex::default(),
            personal_changed: Notify::new(),
            personal_outcomes: broadcast::channel(PLAYED_EVENTS).0,
        }
    }
}

#[derive(Default)]
struct DecodedClips {
    clips: BTreeMap<[u8; 32], (Arc<SoundClip>, u64)>,
    uses: u64,
}

impl SoundboardClips {
    /// Replaces the default pack: ids outside [`DEFAULT_SOUND_IDS`] are
    /// left out.
    pub(crate) fn set_defaults(&self, clips: BTreeMap<u16, Arc<SoundClip>>) {
        *self.defaults.lock().unwrap_or_else(PoisonError::into_inner) = clips
            .into_iter()
            .filter(|(id, _)| DEFAULT_SOUND_IDS.contains(id))
            .collect();
    }

    pub(crate) fn default_clip(&self, id: u16) -> Option<Arc<SoundClip>> {
        self.defaults
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&id)
            .cloned()
    }

    /// The decoded clip of the blob `hash` names, if kept.
    pub(crate) fn decoded(&self, hash: &[u8; 32]) -> Option<Arc<SoundClip>> {
        let mut decoded = self.decoded.lock().unwrap_or_else(PoisonError::into_inner);
        decoded.uses = decoded.uses.wrapping_add(1);
        let uses = decoded.uses;
        decoded.clips.get_mut(hash).map(|(clip, used)| {
            *used = uses;
            Arc::clone(clip)
        })
    }

    /// Keeps `clip`, the decoded blob `hash` names, past the least used one.
    pub(crate) fn insert(&self, hash: [u8; 32], clip: Arc<SoundClip>) {
        let mut decoded = self.decoded.lock().unwrap_or_else(PoisonError::into_inner);
        decoded.uses = decoded.uses.wrapping_add(1);
        let uses = decoded.uses;
        if decoded.clips.len() >= DECODED_CLIPS && !decoded.clips.contains_key(&hash) {
            let least = decoded
                .clips
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(hash, _)| *hash);
            if let Some(least) = least {
                decoded.clips.remove(&least);
            }
        }
        decoded.clips.insert(hash, (clip, uses));
    }

    /// Asks for `sound_id`'s clip of `room_id` in the background; nothing
    /// when it is asked for already or [`WANTED_CLIPS`] wait.
    pub(crate) fn want(&self, room_id: RoomId, sound_id: RoomOperationId) {
        let mut wanted = self.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        if wanted.len() >= WANTED_CLIPS || wanted.contains(&(room_id, sound_id)) {
            return;
        }
        wanted.push_back((room_id, sound_id));
        drop(wanted);
        self.wanted_changed.notify_one();
    }

    /// Asks for personal clip `want.hash` in the background; nothing when it is asked for
    /// already or [`WANTED_CLIPS`] wait.
    pub(crate) fn want_personal(&self, want: PersonalClipWant) {
        let mut wanted = self
            .personal_wanted
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if wanted.len() >= WANTED_CLIPS || wanted.iter().any(|queued| queued.hash == want.hash) {
            return;
        }
        wanted.push_back(want);
        drop(wanted);
        self.personal_changed.notify_one();
    }

    /// The next personal clip asked for, waiting until there is one.
    pub(crate) async fn next_personal_wanted(&self) -> PersonalClipWant {
        loop {
            let changed = self.personal_changed.notified();
            if let Some(next) = self
                .personal_wanted
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop_front()
            {
                return next;
            }
            changed.await;
        }
    }

    /// Tells whoever listens how a personal clip asked for ended.
    pub(crate) fn tell_personal(&self, outcome: PersonalClipOutcome) {
        let _ = self.personal_outcomes.send(outcome);
    }

    /// How each personal clip asked for ends, from now on.
    pub fn personal_outcomes(&self) -> broadcast::Receiver<PersonalClipOutcome> {
        self.personal_outcomes.subscribe()
    }

    /// The next clip asked for, waiting until there is one.
    pub(crate) async fn next_wanted(&self) -> (RoomId, RoomOperationId) {
        loop {
            let changed = self.wanted_changed.notified();
            if let Some(next) = self
                .wanted
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop_front()
            {
                return next;
            }
            changed.await;
        }
    }
}

/// What a voice session plays sounds as: its call's scope and this device's
/// run in it, the signing device, and what it reads the call's authority
/// and clips from.
pub(crate) struct SoundboardSetup {
    pub(crate) scope: SoundboardScope,
    pub(crate) run_id: SoundboardRunId,
    pub(crate) account_id: AccountId,
    pub(crate) device: Arc<DeviceKeyBundle>,
    pub(crate) authority: Arc<dyn SoundboardAuthority>,
    pub(crate) clips: Arc<SoundboardClips>,
}

impl SoundboardSetup {
    /// A DIRECT call's: its session id is the scope, `run_id` one random
    /// id for the call.
    pub(crate) fn direct(
        session_id: AudioSessionId,
        run_id: SoundboardRunId,
        account_id: AccountId,
        device: Arc<DeviceKeyBundle>,
        clips: Arc<SoundboardClips>,
    ) -> Self {
        Self {
            scope: SoundboardScope::direct(session_id),
            run_id,
            account_id,
            device,
            authority: Arc::new(DirectCall),
            clips,
        }
    }
}

/// A DIRECT link's authenticated peer device, the only origin a DIRECT
/// call's play may have.
#[derive(Clone, Copy, Debug)]
pub(super) struct DirectOrigin {
    pub(super) account_id: AccountId,
    pub(super) device_id: DeviceId,
    pub(super) device_generation: u32,
    pub(super) signing_key: Ed25519PublicKey,
}

/// Where an admitted play's clip comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ClipSource {
    Default(u16),
    Space {
        room_id: RoomId,
        sound_id: RoomOperationId,
        hash: [u8; 32],
    },
    /// A sound of `owner`'s own library, by content.
    Personal {
        hash: [u8; 32],
        bytes: u32,
        owner: AccountId,
    },
}

/// A play [`Soundboard::admit`] took.
#[derive(Clone, Debug)]
pub(super) struct Admitted {
    pub(super) sender: VoiceSpeaker,
    pub(super) pack: SoundPackRef,
    pub(super) sound: SoundRef,
    pub(super) personal: Option<PersonalSoundPlayRef>,
    pub(super) clip: ClipSource,
}

/// One sender's play bucket.
#[derive(Clone, Copy, Debug)]
pub(super) struct PlayBucket {
    tokens: u32,
    /// Since when the spent tokens refill.
    at_ms: u64,
}

impl PlayBucket {
    pub(super) const fn full(now_ms: u64) -> Self {
        Self {
            tokens: SOUNDBOARD_BURST,
            at_ms: now_ms,
        }
    }

    fn refill(&mut self, now_ms: u64) {
        let regained = now_ms.saturating_sub(self.at_ms) / SOUNDBOARD_REFILL_MS;
        if regained == 0 {
            return;
        }
        let tokens = u64::from(self.tokens).saturating_add(regained);
        if tokens >= u64::from(SOUNDBOARD_BURST) {
            self.tokens = SOUNDBOARD_BURST;
            self.at_ms = now_ms;
        } else {
            // Below the burst, so it fits.
            self.tokens = tokens as u32;
            self.at_ms += regained * SOUNDBOARD_REFILL_MS;
        }
    }

    /// Takes one play at `now_ms`; when spent, how long until one is back.
    pub(super) fn take(&mut self, now_ms: u64) -> Result<(), u64> {
        self.refill(now_ms);
        if self.tokens == SOUNDBOARD_BURST {
            self.at_ms = now_ms;
        }
        if self.tokens == 0 {
            return Err((self.at_ms + SOUNDBOARD_REFILL_MS)
                .saturating_sub(now_ms)
                .max(1));
        }
        self.tokens -= 1;
        Ok(())
    }

    fn is_full(&mut self, now_ms: u64) -> bool {
        self.refill(now_ms);
        self.tokens == SOUNDBOARD_BURST
    }
}

/// One voice session's soundboard (see the module doc).
pub(super) struct Soundboard {
    setup: SoundboardSetup,
    player: SoundPlayer<SoundSender>,
    bucket: PlayBucket,
    /// The sequence of this device's last play in its run.
    sequence: u64,
    /// Each sender heard here's bucket; a full one is forgotten.
    listeners: BTreeMap<AccountId, PlayBucket>,
    /// Each sender run's highest sequence and when it was last heard.
    runs: HashMap<(AccountId, SoundboardRunId), (u64, u64)>,
    /// The Space sounds asked for this session, once each.
    wanted: BTreeSet<RoomOperationId>,
    counters: Arc<Mutex<SoundboardCounters>>,
    events: broadcast::Sender<SoundboardPlayed>,
}

impl Soundboard {
    pub(super) fn new(
        setup: SoundboardSetup,
        counters: Arc<Mutex<SoundboardCounters>>,
        events: broadcast::Sender<SoundboardPlayed>,
        now_ms: u64,
    ) -> Self {
        Self {
            setup,
            player: SoundPlayer::new(),
            bucket: PlayBucket::full(now_ms),
            sequence: 0,
            listeners: BTreeMap::new(),
            runs: HashMap::new(),
            wanted: BTreeSet::new(),
            counters,
            events,
        }
    }

    /// Moves the soundboard to the call this device is in now (round 2 bug:
    /// a channel switch keeps the attached media): plays are signed and
    /// checked for `scope` from now on, under the new join's `run_id`, with
    /// the sequence starting again at 1. Clips of the old call stop, and the
    /// old call's sender runs and buckets go; the local account's own bucket
    /// stays, so a switch never refills it.
    pub(super) fn rescope(&mut self, scope: SoundboardScope, run_id: SoundboardRunId) {
        if self.setup.scope == scope && self.setup.run_id == run_id {
            return;
        }
        self.setup.scope = scope;
        self.setup.run_id = run_id;
        self.sequence = 0;
        self.player.clear();
        self.listeners.clear();
        self.runs.clear();
        self.wanted.clear();
    }

    /// The call this soundboard plays in.
    #[cfg(test)]
    pub(super) fn scope(&self) -> SoundboardScope {
        self.setup.scope
    }

    fn count(&self, counter: impl FnOnce(&mut SoundboardCounters) -> &mut u64) {
        let mut counters = self.counters.lock().unwrap_or_else(PoisonError::into_inner);
        let value = counter(&mut counters);
        *value = value.saturating_add(1);
    }

    /// The clip this device plays `sound` of `pack` with, once the pack is
    /// one the call resolves and the local account may play.
    fn own_clip(
        &self,
        pack: SoundPackRef,
        sound: SoundRef,
        personal: Option<&PersonalSoundPlayRef>,
    ) -> Result<Arc<SoundClip>, SoundboardPlayError> {
        let resolvable = pack == SoundPackRef::DEFAULT
            || (pack.is_personal() && personal.is_some())
            || matches!(
                self.setup.scope,
                SoundboardScope::Space { room_id, .. } if pack.room_id() == Some(room_id)
            );
        if !resolvable {
            return Err(SoundboardPlayError::PackUnavailable);
        }
        if pack.is_personal()
            && let SoundboardScope::Space { room_id, .. } = self.setup.scope
            && !self.setup.authority.personal_sounds_allowed(room_id)
        {
            return Err(SoundboardPlayError::PackUnavailable);
        }
        if let SoundboardScope::Space {
            room_id,
            channel_id,
        } = self.setup.scope
            && !self
                .setup
                .authority
                .may_play(room_id, channel_id, self.setup.account_id)
        {
            return Err(SoundboardPlayError::NotPermitted);
        }
        self.source(pack, sound, personal, self.setup.account_id)
            .and_then(|source| self.clip(source))
            .ok_or(SoundboardPlayError::ClipUnavailable)
    }

    fn clip(&self, source: ClipSource) -> Option<Arc<SoundClip>> {
        match source {
            ClipSource::Default(id) => self.setup.clips.default_clip(id),
            ClipSource::Space { hash, .. } | ClipSource::Personal { hash, .. } => {
                self.setup.clips.decoded(&hash)
            }
        }
    }

    /// Signs this device's play of `sound` of `pack` at `now_ms` and returns
    /// it with its clip: the pack checked, the local account's standing
    /// checked and its bucket spent before anything is signed. A clip not on
    /// this device is asked for and refused.
    pub(super) fn sign_own(
        &mut self,
        pack: SoundPackRef,
        sound: SoundRef,
        personal: Option<PersonalSoundPlayRef>,
        now_ms: u64,
    ) -> Result<(SoundboardPlay, Arc<SoundClip>), SoundboardPlayError> {
        let clip = match self.own_clip(pack, sound, personal.as_ref()) {
            Ok(clip) => clip,
            Err(SoundboardPlayError::ClipUnavailable) => {
                if let (Some(room_id), Some(sound_id)) = (pack.room_id(), sound.space_id()) {
                    self.ask_for(room_id, sound_id);
                }
                if let Some(personal) = &personal {
                    self.ask_for_personal(personal, self.setup.account_id);
                }
                return Err(SoundboardPlayError::ClipUnavailable);
            }
            Err(error) => return Err(error),
        };
        if let Err(retry_after_ms) = self.bucket.take(now_ms) {
            self.count(|counters| &mut counters.rate_limited);
            return Err(SoundboardPlayError::RateLimited { retry_after_ms });
        }
        let sequence = self.sequence.saturating_add(1);
        let play = self
            .setup
            .device
            .sign_soundboard_play(SoundboardPlayUnsigned {
                version: WireVersion::new(),
                scope: self.setup.scope,
                sender_account_id: self.setup.account_id,
                sender_device_id: self.setup.device.device_id(),
                sender_device_generation: self.setup.device.generation(),
                run_id: self.setup.run_id,
                sequence,
                created_at_ms: now_ms,
                pack,
                sound,
                ext: personal
                    .map(SoundboardPlayExt::of_personal)
                    .unwrap_or_default(),
            })
            .map_err(|_| SoundboardPlayError::Unavailable)?;
        self.sequence = sequence;
        self.count(|counters| &mut counters.played);
        Ok((play, clip))
    }

    /// Starts this device's own play on its player, at the master volume.
    pub(super) fn start_own(&mut self, play: &SoundboardPlay, clip: Arc<SoundClip>, muted: bool) {
        self.player.start(SoundSender::LocalSender, clip);
        self.tell(SoundboardPlayed {
            sender_account_id: self.setup.account_id,
            pack: play.unsigned.pack,
            sound: play.unsigned.sound,
            personal: play.unsigned.ext.personal.clone(),
            local: true,
            muted,
            pending: false,
        });
    }

    /// Plays `clip` on this device only.
    pub(super) fn preview(&mut self, clip: Arc<SoundClip>) {
        self.player.start(SoundSender::LocalPreview, clip);
    }

    /// Stops this device's preview, if one plays.
    pub(super) fn stop_preview(&mut self) {
        self.player.stop(SoundSender::LocalPreview);
    }

    /// Whether the local account blocked `account_id`, whose admitted plays
    /// are relayed but never played here.
    pub(super) fn blocks_sender(&self, account_id: AccountId) -> bool {
        self.setup.authority.blocked(account_id)
    }

    /// Checks one play that arrived on a link (see the module doc's
    /// order); `direct` is the link's peer on a DIRECT call. `None` for a
    /// play dropped, counted unless it is this device's own.
    pub(super) fn admit(
        &mut self,
        play: &SoundboardPlay,
        direct: Option<DirectOrigin>,
        now_ms: u64,
    ) -> Option<Admitted> {
        let unsigned = &play.unsigned;
        if play.validate_shape().is_err() || unsigned.scope != self.setup.scope {
            return self.invalid();
        }
        if unsigned.sender_device_id == self.setup.device.device_id() {
            return None;
        }
        if now_ms.saturating_sub(unsigned.created_at_ms) > SOUNDBOARD_MAX_AGE_MS
            || unsigned.created_at_ms > now_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS)
        {
            return self.invalid();
        }
        let account_id = unsigned.sender_account_id;
        let key = match unsigned.scope {
            SoundboardScope::Space { room_id, .. } => self.setup.authority.device_key(
                room_id,
                account_id,
                unsigned.sender_device_id,
                unsigned.sender_device_generation,
            ),
            SoundboardScope::Direct { .. } => direct
                .filter(|origin| {
                    origin.account_id == account_id
                        && origin.device_id == unsigned.sender_device_id
                        && origin.device_generation == unsigned.sender_device_generation
                })
                .map(|origin| origin.signing_key),
            SoundboardScope::Unknown { .. } => None,
        };
        let Some(key) = key else {
            return self.invalid();
        };
        if verify_soundboard_play_signature(key, play).is_err() {
            return self.invalid();
        }
        if let SoundboardScope::Space {
            room_id,
            channel_id,
        } = unsigned.scope
            && (!self
                .setup
                .authority
                .may_play(room_id, channel_id, account_id)
                || (unsigned.pack.is_personal()
                    && !self.setup.authority.personal_sounds_allowed(room_id)))
        {
            return self.invalid();
        }
        self.runs
            .retain(|_, (_, heard_ms)| now_ms.saturating_sub(*heard_ms) < RUN_MEMORY_MS);
        let run_key = (account_id, unsigned.run_id);
        let heard = self.runs.get(&run_key).map_or(0, |(sequence, _)| *sequence);
        if unsigned.sequence <= heard {
            return self.invalid();
        }
        // The sender's bucket is charged before the run table learns the run: a refused play
        // stores nothing, so a flood of fresh run ids cannot grow the table.
        self.listeners.retain(|_, bucket| !bucket.is_full(now_ms));
        if self
            .listeners
            .entry(account_id)
            .or_insert(PlayBucket::full(now_ms))
            .take(now_ms)
            .is_err()
        {
            self.count(|counters| &mut counters.rate_limited);
            return None;
        }
        self.runs.insert(run_key, (unsigned.sequence, now_ms));
        let personal = unsigned.ext.personal.as_ref();
        let Some(clip) = self.source(unsigned.pack, unsigned.sound, personal, account_id) else {
            return self.invalid();
        };
        Some(Admitted {
            sender: VoiceSpeaker {
                account_id,
                device_id: unsigned.sender_device_id,
            },
            pack: unsigned.pack,
            sound: unsigned.sound,
            personal: personal.cloned(),
            clip,
        })
    }

    /// Where `sound` of `pack` plays from: a default id the default pack
    /// holds, a sound of a Space's playable pack, or a personal sound of
    /// `owner`'s library by content.
    fn source(
        &self,
        pack: SoundPackRef,
        sound: SoundRef,
        personal: Option<&PersonalSoundPlayRef>,
        owner: AccountId,
    ) -> Option<ClipSource> {
        if pack.is_personal() {
            let personal = personal?;
            return Some(ClipSource::Personal {
                hash: personal.clip.blob_hash,
                bytes: personal.clip.bytes,
                owner,
            });
        }
        match (pack.room_id(), sound.default_id(), sound.space_id()) {
            (None, Some(id), None) if pack == SoundPackRef::DEFAULT => DEFAULT_SOUND_IDS
                .contains(&id)
                .then_some(ClipSource::Default(id)),
            (Some(room_id), None, Some(sound_id)) => Some(ClipSource::Space {
                room_id,
                sound_id,
                hash: self.setup.authority.playable_clip(room_id, sound_id)?,
            }),
            _ => None,
        }
    }

    fn invalid(&self) -> Option<Admitted> {
        self.count(|counters| &mut counters.dropped_invalid);
        None
    }

    /// Plays an admitted play, muted here or not, so a clip keeps its
    /// timeline when unmuted; one whose clip is not on this device is
    /// dropped as missing and its Space clip asked for. Whether it started.
    pub(super) fn play_admitted(&mut self, admitted: Admitted, muted: bool) -> bool {
        let Some(clip) = self.clip(admitted.clip) else {
            self.count(|counters| &mut counters.dropped_missing);
            match (admitted.clip, &admitted.personal) {
                (
                    ClipSource::Space {
                        room_id, sound_id, ..
                    },
                    _,
                ) => self.ask_for(room_id, sound_id),
                (ClipSource::Personal { owner, .. }, Some(personal)) => {
                    self.ask_for_personal(personal, owner);
                    // The chip says it is on its way rather than nothing at all.
                    self.tell(SoundboardPlayed {
                        sender_account_id: admitted.sender.account_id,
                        pack: admitted.pack,
                        sound: admitted.sound,
                        personal: admitted.personal.clone(),
                        local: false,
                        muted,
                        pending: true,
                    });
                }
                _ => {}
            }
            return false;
        };
        if muted {
            self.count(|counters| &mut counters.dropped_muted);
        } else {
            self.count(|counters| &mut counters.heard);
        }
        self.player
            .start(SoundSender::Speaker(admitted.sender), clip);
        self.tell(SoundboardPlayed {
            sender_account_id: admitted.sender.account_id,
            pack: admitted.pack,
            sound: admitted.sound,
            personal: admitted.personal,
            local: false,
            muted,
            pending: false,
        });
        true
    }

    /// Asks for a personal clip by hash, at every play until it is here: a fetch that found
    /// no holder is tried again the next time the sound plays.
    fn ask_for_personal(&self, personal: &PersonalSoundPlayRef, owner: AccountId) {
        self.setup.clips.want_personal(PersonalClipWant {
            hash: personal.clip.blob_hash,
            bytes: personal.clip.bytes,
            owner,
            room_id: self.setup.scope.room_id(),
        });
    }

    /// Asks for a Space clip once this session.
    fn ask_for(&mut self, room_id: RoomId, sound_id: RoomOperationId) {
        if self.wanted.insert(sound_id) {
            self.setup.clips.want(room_id, sound_id);
        }
    }

    fn tell(&self, played: SoundboardPlayed) {
        // Nobody listening is fine: the event is only for a sound chip.
        let _ = self.events.send(played);
    }

    /// One frame of every clip playing, each advanced by 20 ms.
    pub(super) fn next_frames(&mut self) -> Vec<(SoundSender, [i16; FRAME_SAMPLES_PER_CHANNEL])> {
        self.player.next_frame()
    }

    /// The remote senders whose clips play now.
    pub(super) fn playing_speakers(&self) -> impl Iterator<Item = VoiceSpeaker> + '_ {
        self.player.playing().filter_map(|sender| match sender {
            SoundSender::Speaker(speaker) => Some(speaker),
            SoundSender::LocalSender | SoundSender::LocalPreview => None,
        })
    }
}

#[cfg(test)]
mod run_table_tests {
    use super::*;
    use hub_crypto::OsEntropy;

    struct Open(AccountId, DeviceId, u32, Ed25519PublicKey);
    impl SoundboardAuthority for Open {
        fn device_key(
            &self,
            _: RoomId,
            account: AccountId,
            device: DeviceId,
            generation: u32,
        ) -> Option<Ed25519PublicKey> {
            (account == self.0 && device == self.1 && generation == self.2).then_some(self.3)
        }
        fn may_play(&self, _: RoomId, _: RoomChannelId, _: AccountId) -> bool {
            true
        }
        fn blocked(&self, _: AccountId) -> bool {
            false
        }
        fn playable_clip(&self, _: RoomId, _: RoomOperationId) -> Option<[u8; 32]> {
            None
        }
    }

    /// MEDIA-L2: a refused play stores no run.
    #[test]
    fn refused_plays_do_not_grow_the_run_table() {
        const T0: u64 = 1_790_000_000_000;
        let scope = SoundboardScope::space(
            RoomId::from_bytes([1; 32]),
            RoomChannelId::from_bytes([2; 32]),
        );
        let attacker = Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap());
        let attacker_account = AccountId::from_bytes([7; 32]);
        let authority = Arc::new(Open(
            attacker_account,
            attacker.device_id(),
            attacker.generation(),
            attacker.signing_key().public_key(),
        ));
        let mut board = Soundboard::new(
            SoundboardSetup {
                scope,
                run_id: SoundboardRunId::from_bytes([9; 16]),
                account_id: AccountId::from_bytes([8; 32]),
                device: Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap()),
                authority,
                clips: Arc::default(),
            },
            Arc::default(),
            broadcast::channel(1).0,
            T0,
        );
        for index in 0..2_000_u32 {
            let mut run = [0_u8; 16];
            run[..4].copy_from_slice(&(index + 1).to_le_bytes());
            run[15] = 1;
            let play = attacker
                .sign_soundboard_play(SoundboardPlayUnsigned {
                    version: WireVersion::new(),
                    scope,
                    sender_account_id: attacker_account,
                    sender_device_id: attacker.device_id(),
                    sender_device_generation: attacker.generation(),
                    run_id: SoundboardRunId::from_bytes(run),
                    sequence: 1,
                    created_at_ms: T0,
                    pack: SoundPackRef::DEFAULT,
                    sound: SoundRef::default_pack(1),
                    ext: Default::default(),
                })
                .unwrap();
            let _ = board.admit(&play, None, T0);
        }
        assert!(
            board.runs.len() <= SOUNDBOARD_BURST as usize,
            "{} runs for one sender",
            board.runs.len()
        );
    }
}

#[cfg(test)]
mod personal_play_tests {
    use super::*;
    use hub_core::{
        codec::ExtensionRegion,
        limits::SOUNDBOARD_PLAY_SENT_EXTENSION_BYTES,
        room_scoped_control::{RoomSoundClipRef, RoomSoundFormat, RoomSoundName},
    };
    use hub_crypto::OsEntropy;

    /// A personal sound's long name never makes this device sign a play that
    /// closes the link to a 0.0.2 listener.
    #[test]
    fn a_long_named_personal_sound_is_signed_within_the_region_0_0_2_reads() {
        const T0: u64 = 1_790_000_000_000;
        let hash = [11; 32];
        let clips = Arc::new(SoundboardClips::default());
        let frames = vec![[7; FRAME_SAMPLES_PER_CHANNEL]; 25];
        clips.insert(hash, Arc::new(SoundClip::from_frames(frames, 500).unwrap()));
        let mut board = Soundboard::new(
            SoundboardSetup::direct(
                AudioSessionId::from_bytes([9; 16]),
                SoundboardRunId::from_bytes([9; 16]),
                AccountId::from_bytes([8; 32]),
                Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap()),
                clips,
            ),
            Arc::default(),
            broadcast::channel(1).0,
            T0,
        );
        let personal = PersonalSoundPlayRef {
            clip: RoomSoundClipRef {
                version: WireVersion::new(),
                format: RoomSoundFormat::OGG_OPUS,
                blob_hash: hash,
                bytes: 1_000,
                duration_ms: 500,
            },
            name: RoomSoundName::new("n".repeat(100)).unwrap(),
            emoji: None,
        };
        let (play, _) = board
            .sign_own(
                SoundPackRef::PERSONAL,
                SoundRef::personal(),
                Some(personal),
                T0,
            )
            .unwrap();
        assert!(play.validate_shape().is_ok());
        assert!(play.unsigned.ext.encoded_len() <= SOUNDBOARD_PLAY_SENT_EXTENSION_BYTES);
        let sent = play.unsigned.ext.personal.unwrap();
        assert_eq!(sent.clip.blob_hash, hash);
        assert!(sent.name.as_str().starts_with("nnnn"));
    }
}
