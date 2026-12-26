//! Soundboard plays through three in-memory session cores (2026-11-18
//! design, section 7.3): each participant's core is driven with explicit
//! 20 ms ticks and plays are handed from one core to another as their links
//! would carry them. The Space's authority is a fixed table here; the
//! application's own reading of a Space is `scoped_room::voice_soundboard`.
//! Assertions are on playout PCM and counters, never on wall-clock time.

use hub_audio::{FRAME_SAMPLES_PER_CHANNEL, PeerVolume, SoundClip};
use hub_core::{
    ids::{AudioSessionId, RoomChannelId, RoomId, RoomOperationId},
    limits::ALLOWED_CLOCK_SKEW_MS,
    soundboard::{
        SoundPackRef, SoundRef, SoundboardPlay, SoundboardPlayUnsigned, SoundboardRunId,
        SoundboardScope,
    },
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use tokio_util::sync::CancellationToken;

use super::{
    super::{
        soundboard::{
            SOUNDBOARD_REFILL_MS, SoundboardAuthority, SoundboardClips, SoundboardCounters,
            SoundboardPlayed,
        },
        voice_forwarding::plan::{LinkRole, LocalSpeech},
    },
    tests::{account, core_with, link_up, tone, tone_amplitude},
    *,
};

const ROOM: RoomId = RoomId::from_bytes([31; 32]);
const CHANNEL: RoomChannelId = RoomChannelId::from_bytes([32; 32]);
/// The Space sound every participant but a missing one holds.
const SPACE_SOUND: RoomOperationId = RoomOperationId::from_bytes([33; 32]);
const SPACE_CLIP_HASH: [u8; 32] = [34; 32];
/// The clip's tone, apart from any voice tone the tests use.
const CLIP_HZ: u32 = 1_000;
/// A plausible Unix time for every play.
const T0: u64 = 1_790_000_000_000;

/// One participant's device: its account, keys, settings and core.
struct Participant {
    account_id: AccountId,
    device: Arc<DeviceKeyBundle>,
    settings: VoiceMediaSettings,
    clips: Arc<SoundboardClips>,
    counters: Arc<Mutex<SoundboardCounters>>,
    played: broadcast::Receiver<SoundboardPlayed>,
    core: SessionCore,
}

impl Participant {
    fn counters(&self) -> SoundboardCounters {
        *self.counters.lock().unwrap()
    }

    /// How loud the clip's tone played over `ticks` ticks, the first left
    /// out: a volume changed just before ramps across it.
    fn heard(&mut self, ticks: usize) -> f64 {
        let mut amplitude = 0.0;
        for tick in 0..ticks {
            if let Some(mix) = self.core.playout(None).unwrap()
                && tick > 0
            {
                amplitude += tone_amplitude(&mix, CLIP_HZ);
            }
        }
        amplitude
    }

    /// A play of this device's, signed outside its own bucket.
    fn sign(&self, unsigned: SoundboardPlayUnsigned) -> SoundboardPlay {
        self.device.sign_soundboard_play(unsigned).unwrap()
    }

    /// The play of default sound 1 this device would send at `at_ms` as
    /// `sequence` of its run, scoped to `scope`.
    fn unsigned(
        &self,
        scope: SoundboardScope,
        sequence: u64,
        at_ms: u64,
    ) -> SoundboardPlayUnsigned {
        SoundboardPlayUnsigned {
            version: WireVersion::new(),
            scope,
            sender_account_id: self.account_id,
            sender_device_id: self.device.device_id(),
            sender_device_generation: self.device.generation(),
            run_id: run(self.account_id),
            sequence,
            created_at_ms: at_ms,
            pack: SoundPackRef::DEFAULT,
            sound: SoundRef::default_pack(1),
            ext: Default::default(),
        }
    }
}

/// The Space as every participant reads it: each account's device key, who
/// may play, and the playable pack.
struct Space {
    keys: BTreeMap<AccountId, (DeviceId, u32, Ed25519PublicKey)>,
    players: BTreeSet<AccountId>,
    /// The accounts the reading device's account blocked.
    blocked: BTreeSet<AccountId>,
}

impl SoundboardAuthority for Space {
    fn device_key(
        &self,
        room_id: RoomId,
        account_id: AccountId,
        device_id: DeviceId,
        generation: u32,
    ) -> Option<Ed25519PublicKey> {
        self.keys
            .get(&account_id)
            .filter(|(device, held, _)| {
                room_id == ROOM && *device == device_id && *held == generation
            })
            .map(|(_, _, key)| *key)
    }

    fn may_play(&self, room_id: RoomId, channel_id: RoomChannelId, account_id: AccountId) -> bool {
        room_id == ROOM && channel_id == CHANNEL && self.players.contains(&account_id)
    }

    fn blocked(&self, account_id: AccountId) -> bool {
        self.blocked.contains(&account_id)
    }

    fn playable_clip(&self, room_id: RoomId, sound_id: RoomOperationId) -> Option<[u8; 32]> {
        (room_id == ROOM && sound_id == SPACE_SOUND).then_some(SPACE_CLIP_HASH)
    }
}

fn run(account_id: AccountId) -> SoundboardRunId {
    SoundboardRunId::from_bytes(account_id.as_bytes()[..16].try_into().unwrap())
}

/// A 500 ms clip of a steady tone.
fn clip() -> Arc<SoundClip> {
    let frame: [i16; FRAME_SAMPLES_PER_CHANNEL] = tone(CLIP_HZ).try_into().unwrap();
    Arc::new(SoundClip::from_frames(vec![frame; 25], 500).unwrap())
}

fn device() -> Arc<DeviceKeyBundle> {
    Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap())
}

/// The participants `markers` name in one Space voice channel, each with
/// the default clip 1 and, unless `missing` names it, the Space clip; those
/// `silent` names lack `USE_SOUNDBOARD`.
fn space_call(markers: &[u8], missing: &[u8], silent: &[u8]) -> Vec<Participant> {
    let devices: Vec<(u8, Arc<DeviceKeyBundle>)> =
        markers.iter().map(|marker| (*marker, device())).collect();
    let space = Arc::new(Space {
        keys: devices
            .iter()
            .map(|(marker, device)| {
                (
                    account(*marker),
                    (
                        device.device_id(),
                        device.generation(),
                        device.signing_key().public_key(),
                    ),
                )
            })
            .collect(),
        players: markers
            .iter()
            .filter(|marker| !silent.contains(marker))
            .map(|marker| account(*marker))
            .collect(),
        blocked: BTreeSet::new(),
    });
    devices
        .into_iter()
        .map(|(marker, device)| {
            let clips = Arc::new(SoundboardClips::default());
            clips.set_defaults(BTreeMap::from([(1, clip())]));
            if !missing.contains(&marker) {
                clips.insert(SPACE_CLIP_HASH, clip());
            }
            participant(SoundboardSetup {
                scope: SoundboardScope::space(ROOM, CHANNEL),
                run_id: run(account(marker)),
                account_id: account(marker),
                device,
                authority: Arc::clone(&space) as Arc<dyn SoundboardAuthority>,
                clips,
            })
        })
        .collect()
}

fn participant(setup: SoundboardSetup) -> Participant {
    let account_id = setup.account_id;
    let device = Arc::clone(&setup.device);
    let clips = Arc::clone(&setup.clips);
    let settings = VoiceMediaSettings::new(CancellationToken::new());
    let counters = Arc::new(Mutex::new(SoundboardCounters::default()));
    let (events, played) = broadcast::channel(16);
    let soundboard = Soundboard::new(setup, Arc::clone(&counters), events, T0);
    Participant {
        account_id,
        device,
        settings: settings.clone(),
        clips,
        counters,
        played,
        core: core_with(settings, soundboard),
    }
}

fn default_sound(
    core: &mut SessionCore,
    at_ms: u64,
) -> Result<SoundboardPlay, SoundboardPlayError> {
    core.start_play(
        SoundPackRef::DEFAULT,
        SoundRef::default_pack(1),
        None,
        at_ms,
    )
}

fn muted() -> PeerVolume {
    PeerVolume {
        gain_percent: 100,
        muted: true,
    }
}

/// The link a play arrives on; no transport stands behind it here.
fn link() -> VoiceLinkId {
    VoiceLinkId::new(1)
}

/// One plays and two hear: the clip's tone is in both listeners' playout,
/// each is told whose play it was, and the sender's own voice frames are
/// byte for byte what they are without the play.
#[test]
fn soundboard_one_plays_and_two_hear_without_touching_the_voice() {
    let mut call = space_call(&[1, 2, 3], &[], &[]);
    let play = default_sound(&mut call[0].core, T0).unwrap();
    for listener in &mut call[1..] {
        assert!(
            listener
                .core
                .receive_play(link(), &play, T0 + 10)
                .is_empty()
        );
        assert!(listener.heard(20) > 50_000.0, "the listener hears the clip");
        assert_eq!(listener.counters().heard, 1);
        let told = listener.played.try_recv().unwrap();
        assert_eq!(told.sender_account_id, account(1));
        assert_eq!(told.sound, SoundRef::default_pack(1));
        assert!(!told.local && !told.muted);
    }
    assert_eq!(call[0].counters().played, 1);
    assert!(call[0].played.try_recv().unwrap().local);
    assert!(
        call[0].heard(20) > 50_000.0,
        "the sender hears its own play"
    );

    // The sender's voice, with and without a play under way.
    let voice = |with_play: bool| {
        let mut sender = space_call(&[1], &[], &[]).remove(0);
        let (_, _) = link_up(&mut sender.core, 2, account(2));
        let mut frames = Vec::new();
        for tick in 0..20_u64 {
            if with_play && tick == 5 {
                default_sound(&mut sender.core, T0).unwrap();
            }
            let outgoing = sender
                .core
                .engine
                .encode_capture(&tone(400), None, 1_000_000 + tick * 20_000, false)
                .unwrap();
            frames.extend(outgoing.into_iter().map(|(_, frame)| frame));
            sender.core.playout(None).unwrap();
        }
        frames
    };
    let plain = voice(false);
    assert!(!plain.is_empty());
    assert_eq!(voice(true), plain, "the clip never enters the encoder");
}

/// A muted soundboard, or a sender's sound volume at nothing, silences that
/// sender's clips here only; the sender's voice volume never touches them.
#[test]
fn soundboard_mutes_are_per_listener_and_apart_from_voice_volume() {
    let mut call = space_call(&[1, 2, 3], &[], &[]);
    call[1].settings.set_soundboard_master(muted());
    call[1].core.apply_volumes();
    let play = default_sound(&mut call[0].core, T0).unwrap();
    for listener in &mut call[1..] {
        listener.core.receive_play(link(), &play, T0 + 10);
    }
    assert!(call[1].heard(20) < 1.0, "a muted soundboard plays nothing");
    assert!(
        call[2].heard(20) > 50_000.0,
        "another listener still hears it"
    );
    assert_eq!(call[1].counters().dropped_muted, 1);
    assert!(call[1].played.try_recv().unwrap().muted);

    call[1]
        .settings
        .set_soundboard_master(PeerVolume::default());
    call[1].settings.set_soundboard_peer_volumes([(
        account(1),
        PeerVolume {
            gain_percent: 0,
            muted: false,
        },
    )]);
    call[1].core.apply_volumes();
    let play = default_sound(&mut call[0].core, T0 + 1_000).unwrap();
    call[1].core.receive_play(link(), &play, T0 + 1_010);
    assert!(
        call[1].heard(20) < 1.0,
        "a sender's sound volume at nothing"
    );
    assert_eq!(call[1].counters().dropped_muted, 2);

    call[1]
        .settings
        .set_soundboard_peer_volumes(Vec::<(AccountId, PeerVolume)>::new());
    call[1].settings.set_peer_volume(account(1), muted());
    call[1].core.apply_volumes();
    let play = default_sound(&mut call[0].core, T0 + 5_000).unwrap();
    call[1].core.receive_play(link(), &play, T0 + 5_010);
    assert!(
        call[1].heard(20) > 50_000.0,
        "the sender's voice volume does not touch its sounds"
    );
    assert_eq!(call[1].counters().heard, 1);
}

/// Five plays inside four seconds: the sender's fourth and fifth are
/// refused with a retry hint, the listeners hear three, and a validly
/// signed extra play past the limit is dropped and counted.
#[test]
fn soundboard_rate_limit_holds_at_the_sender_and_every_listener() {
    let mut call = space_call(&[1, 2, 3], &[], &[]);
    let mut sent = Vec::new();
    for index in 0..5_u64 {
        match default_sound(&mut call[0].core, T0 + index * 100) {
            Ok(play) => sent.push(play),
            Err(SoundboardPlayError::RateLimited { retry_after_ms }) => {
                assert!(index >= 3, "play {index} was refused");
                assert!(retry_after_ms > 0 && retry_after_ms <= SOUNDBOARD_REFILL_MS);
            }
            Err(error) => panic!("unexpected refusal {error}"),
        }
    }
    assert_eq!(sent.len(), 3);
    assert_eq!(call[0].counters().rate_limited, 2);
    for listener in &mut call[1..] {
        for play in &sent {
            listener.core.receive_play(link(), play, T0 + 500);
            listener.heard(2);
        }
        assert_eq!(listener.counters().heard, 3);
    }

    let forged = call[0].sign(call[0].unsigned(SoundboardScope::space(ROOM, CHANNEL), 9, T0 + 500));
    call[1].core.receive_play(link(), &forged, T0 + 600);
    assert_eq!(call[1].counters().heard, 3);
    assert_eq!(call[1].counters().rate_limited, 1);
}

/// A listener without the clip drops the play as missing and asks for the
/// clip once, however often it is played; the others hear it and the call
/// goes on.
#[test]
fn soundboard_missing_clip_is_dropped_and_fetched_once() {
    let mut call = space_call(&[1, 2, 3], &[2], &[]);
    let pack = SoundPackRef::space(ROOM);
    let sound = SoundRef::space(SPACE_SOUND);
    for (index, at_ms) in [T0, T0 + 2_500].into_iter().enumerate() {
        let play = call[0].core.start_play(pack, sound, None, at_ms).unwrap();
        call[1].core.receive_play(link(), &play, at_ms + 10);
        call[2].core.receive_play(link(), &play, at_ms + 10);
        assert_eq!(call[1].counters().dropped_missing, index as u64 + 1);
        assert!(call[2].heard(20) > 50_000.0, "who holds the clip hears it");
    }
    assert_eq!(
        call[1]
            .clips
            .wanted
            .lock()
            .unwrap()
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        vec![(ROOM, SPACE_SOUND)],
        "the clip is asked for once"
    );
    let play = default_sound(&mut call[0].core, T0 + 5_000).unwrap();
    call[1].core.receive_play(link(), &play, T0 + 5_010);
    assert!(call[1].heard(20) > 50_000.0, "the call goes on");
}

/// Forwarder mode: the speaker's play reaches the listener through the
/// forwarder, which relays it unchanged; a play the forwarder altered fails
/// its origin signature, and one arriving on two paths plays once.
#[test]
fn soundboard_play_reaches_a_listener_through_a_forwarder_unforgeable_and_once() {
    let mut call = space_call(&[1, 2, 3], &[], &[]);
    let (from_speaker, to_listener) = (VoiceLinkId::new(1), VoiceLinkId::new(2));
    let (events, _events) = mpsc::unbounded_channel();
    let forwarder_device = Arc::clone(&call[1].device);
    let devices: Vec<_> = call
        .iter()
        .map(|member| member.device.device_id())
        .collect();
    call[1].core.set_forwarding(Some(ForwardingPlan {
        local: LocalSpeech {
            device: forwarder_device,
            speaker: VoiceSpeaker {
                account_id: account(2),
                device_id: devices[1],
            },
            room_id: ROOM,
            channel_id: CHANNEL,
            join_id: VoiceJoinId::from_bytes([2; 16]),
        },
        forwarding: true,
        roles: BTreeMap::from([
            (
                from_speaker,
                LinkRole::Listener {
                    speaker: VoiceSpeaker {
                        account_id: account(1),
                        device_id: devices[0],
                    },
                    deafened: false,
                },
            ),
            (
                to_listener,
                LinkRole::Listener {
                    speaker: VoiceSpeaker {
                        account_id: account(3),
                        device_id: devices[2],
                    },
                    deafened: false,
                },
            ),
        ]),
        directory: BTreeMap::new(),
        events,
    }));

    let play = default_sound(&mut call[0].core, T0).unwrap();
    let relayed = call[1].core.receive_play(from_speaker, &play, T0 + 10);
    assert_eq!(
        relayed,
        vec![to_listener],
        "the forwarder relays to its listener"
    );
    assert_eq!(call[1].counters().heard, 1, "and plays it itself");

    let mut altered_sound = play.clone();
    altered_sound.unsigned.sound = SoundRef::default_pack(2);
    let mut altered_sender = play.clone();
    altered_sender.unsigned.sender_account_id = account(2);
    for altered in [&altered_sound, &altered_sender] {
        call[2].core.receive_play(link(), altered, T0 + 20);
    }
    assert_eq!(call[2].counters().dropped_invalid, 2);

    call[2].core.receive_play(link(), &play, T0 + 20);
    call[2]
        .core
        .receive_play(VoiceLinkId::new(3), &play, T0 + 30);
    assert_eq!(
        call[2].counters().heard,
        1,
        "a play on two paths plays once"
    );
    assert_eq!(call[2].counters().dropped_invalid, 3);
    assert!(call[2].heard(20) > 50_000.0);
}

/// A play from an account the local one blocked is never heard here, yet a
/// forwarder still relays it to its listeners, so the block shows to
/// nobody; the listener, which blocked nobody, hears it.
#[test]
fn soundboard_play_of_a_blocked_sender_is_relayed_but_never_heard() {
    let mut call = space_call(&[1, 2, 3], &[], &[]);
    let space = Arc::new(Space {
        keys: call
            .iter()
            .map(|member| {
                (
                    member.account_id,
                    (
                        member.device.device_id(),
                        member.device.generation(),
                        member.device.signing_key().public_key(),
                    ),
                )
            })
            .collect(),
        players: call.iter().map(|member| member.account_id).collect(),
        blocked: BTreeSet::from([account(1)]),
    });
    let clips = Arc::new(SoundboardClips::default());
    clips.set_defaults(BTreeMap::from([(1, clip())]));
    call[1] = participant(SoundboardSetup {
        scope: SoundboardScope::space(ROOM, CHANNEL),
        run_id: run(account(2)),
        account_id: account(2),
        device: Arc::clone(&call[1].device),
        authority: space,
        clips,
    });
    let (from_speaker, to_listener) = (VoiceLinkId::new(1), VoiceLinkId::new(2));
    let (events, _events) = mpsc::unbounded_channel();
    let devices: Vec<_> = call
        .iter()
        .map(|member| member.device.device_id())
        .collect();
    let forwarder_device = Arc::clone(&call[1].device);
    call[1].core.set_forwarding(Some(ForwardingPlan {
        local: LocalSpeech {
            device: forwarder_device,
            speaker: VoiceSpeaker {
                account_id: account(2),
                device_id: devices[1],
            },
            room_id: ROOM,
            channel_id: CHANNEL,
            join_id: VoiceJoinId::from_bytes([2; 16]),
        },
        forwarding: true,
        roles: BTreeMap::from([
            (
                from_speaker,
                LinkRole::Listener {
                    speaker: VoiceSpeaker {
                        account_id: account(1),
                        device_id: devices[0],
                    },
                    deafened: false,
                },
            ),
            (
                to_listener,
                LinkRole::Listener {
                    speaker: VoiceSpeaker {
                        account_id: account(3),
                        device_id: devices[2],
                    },
                    deafened: false,
                },
            ),
        ]),
        directory: BTreeMap::new(),
        events,
    }));

    let play = default_sound(&mut call[0].core, T0).unwrap();
    assert_eq!(
        call[1].core.receive_play(from_speaker, &play, T0 + 10),
        vec![to_listener],
        "the blocking forwarder still relays the play"
    );
    assert_eq!(call[1].counters().heard, 0);
    assert_eq!(call[1].counters().dropped_muted, 0);
    assert!(
        call[1].played.try_recv().is_err(),
        "nobody is told of a blocked sender's play"
    );
    assert!(
        call[1].heard(20) < 1_000.0,
        "the blocking device hears nothing"
    );

    call[2].core.receive_play(to_listener, &play, T0 + 20);
    assert_eq!(call[2].counters().heard, 1);
    assert!(call[2].heard(20) > 50_000.0, "the listener hears it");
}

/// Every refusal of a received play drops and counts it, and the call goes
/// on: another scope, a stale or future time, a bad signature, a replayed
/// sequence, a sender without `USE_SOUNDBOARD`, and a DIRECT play naming a
/// Space pack.
#[test]
fn soundboard_refuses_foreign_stale_forged_replayed_and_unpermitted_plays() {
    let mut call = space_call(&[1, 2, 4], &[], &[4]);
    let space = SoundboardScope::space(ROOM, CHANNEL);
    let (sender, rest) = call.split_first_mut().unwrap();
    let (listener, rest) = rest.split_first_mut().unwrap();
    let unpermitted = &rest[0];

    let refused = [
        sender.sign(sender.unsigned(
            SoundboardScope::space(ROOM, RoomChannelId::from_bytes([35; 32])),
            1,
            T0,
        )),
        sender.sign(sender.unsigned(space, 2, T0 - 6_000)),
        sender.sign(sender.unsigned(space, 3, T0 + ALLOWED_CLOCK_SKEW_MS + 1_000)),
        {
            let mut forged = sender.sign(sender.unsigned(space, 4, T0));
            forged.device_signature = Ed25519Signature::from_bytes([7; 64]);
            forged
        },
        unpermitted.sign(unpermitted.unsigned(space, 1, T0)),
    ];
    for play in &refused {
        listener.core.receive_play(link(), play, T0);
    }
    assert_eq!(listener.counters().dropped_invalid, 5);

    let valid = sender.sign(sender.unsigned(space, 5, T0));
    listener.core.receive_play(link(), &valid, T0);
    listener.core.receive_play(link(), &valid, T0 + 10);
    assert_eq!(
        listener.counters().dropped_invalid,
        6,
        "a replay is refused"
    );
    assert_eq!(listener.counters().heard, 1, "the call goes on");
    assert!(listener.heard(20) > 50_000.0);

    // A DIRECT call: a play naming a Space pack is malformed there.
    let session = AudioSessionId::from_bytes([36; 16]);
    let mut direct = participant(SoundboardSetup::direct(
        session,
        run(account(5)),
        account(5),
        device(),
        Arc::new(SoundboardClips::default()),
    ));
    let mut unsigned = sender.unsigned(SoundboardScope::direct(session), 6, T0);
    unsigned.pack = SoundPackRef::space(ROOM);
    unsigned.sound = SoundRef::space(SPACE_SOUND);
    let space_pack = SoundboardPlay {
        version: WireVersion::new(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([7; 64]),
    };
    direct.core.receive_play(link(), &space_pack, T0);
    assert_eq!(direct.counters().dropped_invalid, 1);
    assert_eq!(
        direct.core.start_play(
            SoundPackRef::space(ROOM),
            SoundRef::space(SPACE_SOUND),
            None,
            T0
        ),
        Err(SoundboardPlayError::PackUnavailable),
        "nor may this device play one there"
    );
}

/// Round 2: a device that switches voice channel keeps its media, and its
/// soundboard follows the switch. After the move a play of the old channel
/// is refused, its own plays name the new channel under the new join with
/// the sequence starting again, and a sender in the new channel is heard.
#[test]
fn soundboard_scope_follows_a_channel_switch_without_reattaching_media() {
    let mut call = space_call(&[1, 2], &[], &[]);
    let old_play = default_sound(&mut call[0].core, T0).unwrap();
    let other = SoundboardScope::space(ROOM, RoomChannelId::from_bytes([37; 32]));
    let new_join = SoundboardRunId::from_bytes([38; 16]);
    call[1]
        .core
        .handle_command(LinkCommand::Soundboard {
            scope: other,
            run_id: new_join,
        })
        .unwrap();
    assert_eq!(call[1].core.soundboard.scope(), other);
    call[1].core.receive_play(link(), &old_play, T0 + 10);
    assert_eq!(
        call[1].counters().dropped_invalid,
        1,
        "the old channel's play is refused after the switch"
    );

    // Back to the shared channel under a new join: both sides play there.
    let back = SoundboardRunId::from_bytes([39; 16]);
    call[1]
        .core
        .handle_command(LinkCommand::Soundboard {
            scope: SoundboardScope::space(ROOM, CHANNEL),
            run_id: back,
        })
        .unwrap();
    let own = default_sound(&mut call[1].core, T0 + 2_100).unwrap();
    assert_eq!(own.unsigned.scope, SoundboardScope::space(ROOM, CHANNEL));
    assert_eq!(own.unsigned.run_id, back);
    assert_eq!(own.unsigned.sequence, 1, "a new join's run starts at 1");
    let heard = default_sound(&mut call[0].core, T0 + 2_200).unwrap();
    call[1].core.receive_play(link(), &heard, T0 + 2_210);
    assert_eq!(call[1].counters().heard, 1);
}

/// Round 2: a preview plays on this device only and its stop silences it,
/// while nothing is signed, sent or counted.
#[test]
fn soundboard_preview_stops_on_request_and_sends_nothing() {
    let mut call = space_call(&[1], &[], &[]);
    call[0]
        .core
        .handle_soundboard(SoundboardRequest::Preview { clip: clip() });
    assert!(call[0].heard(10) > 20_000.0, "the preview plays");
    call[0]
        .core
        .handle_soundboard(SoundboardRequest::StopPreview);
    assert!(call[0].heard(5) < 1.0, "the stop silences it");
    assert_eq!(call[0].counters(), SoundboardCounters::default());
}
