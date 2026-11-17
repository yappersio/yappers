use std::time::Duration;

use hub_app::ViewerEvent;
use hub_core::wire::AudioCodecProfile;
use serde_json::json;
use tokio::{sync::mpsc, time::timeout};

use super::frame::encode_frame_batch;
use super::*;
use crate::commands::CommandError;
use crate::state::AppLockErrorKind;

fn open_state() -> (tempfile::TempDir, DesktopState) {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    (directory, state)
}

fn settings_input() -> ShareSettingsInput {
    serde_json::from_value(json!({
        "quality": { "resolution": "p1080", "frameRate": 30 },
        "stream": {
            "codec": "h264_annexb", "width": 1920, "height": 1080, "fps": 30, "audio": false
        }
    }))
    .unwrap()
}

fn peer() -> StreamPeerDto {
    serde_json::from_value(json!({ "accountId": "ab".repeat(32), "deviceId": "cd".repeat(32) }))
        .unwrap()
}

/// The "Help relay calls and streams" choice the settings answer holds.
fn help_relay_of(settings: &ScreenShareSettingsResponse) -> bool {
    serde_json::to_value(settings).unwrap()["helpRelay"]
        .as_bool()
        .unwrap()
}

fn kind_of<T: std::fmt::Debug>(result: Result<T, DesktopStateError>) -> ScreenShareErrorKind {
    match result {
        Err(DesktopStateError::ScreenShare(kind)) => kind,
        other => panic!("expected a screen share refusal, got {other:?}"),
    }
}

fn assert_app_locked<T: std::fmt::Debug>(result: Result<T, DesktopStateError>) {
    match result {
        Err(DesktopStateError::AppLock(AppLockErrorKind::Locked)) => {}
        other => panic!("expected the app lock to refuse, got {other:?}"),
    }
}

fn frame_message(generation: u64, sequence: u64, keyframe: bool, payload: &[u8]) -> Vec<u8> {
    FrameHeader {
        keyframe,
        codec: AudioCodecProfile::H264_ANNEXB,
        track: hub_app::TrackKind::SCREEN,
        encoding: 0,
        temporal: 0,
        generation,
        sequence,
        timestamp_us: sequence * 33_000,
        capture_unix_us: 0,
    }
    .message(payload)
}

/// Pushes one frame message as a one-record batch and answers its outcome.
fn push_one(state: &DesktopState, message: &[u8]) -> Result<PushOutcomeDto, DesktopStateError> {
    state
        .screen_share_push_frames(&encode_frame_batch(0, &[(0, message)]))
        .map(|outcomes| outcomes[0])
}

fn hold_share(state: &DesktopState, generation: u64) {
    hold_track(state, hub_app::TrackKind::SCREEN, generation);
}

fn hold_track(state: &DesktopState, track: hub_app::TrackKind, generation: u64) {
    lock(&state.screen_share.publish).insert(track, PublishSlot::new(generation));
}

fn settings_with_sound() -> ShareSettingsInput {
    serde_json::from_value(json!({
        "quality": { "resolution": "p1080", "frameRate": 30 },
        "stream": {
            "codec": "h264_annexb", "width": 1920, "height": 1080, "fps": 30, "audio": true
        }
    }))
    .unwrap()
}

/// The stream volume the settings answer holds.
fn stream_volume_of(settings: &ScreenShareSettingsResponse) -> serde_json::Value {
    serde_json::to_value(settings).unwrap()["streamVolume"].clone()
}

fn hold_watch(state: &DesktopState, channel: u32) -> (watch::Receiver<u64>, Arc<Notify>) {
    let (acks, view) = FrameAcks::new();
    let cancel = Arc::new(Notify::new());
    lock(&state.screen_share.watch).insert(
        channel,
        WatchSlot {
            id: u64::from(channel),
            sink: Arc::new(|_| true),
            acks,
            cancel: Arc::clone(&cancel),
        },
    );
    (view, cancel)
}

#[test]
fn every_hub_app_refusal_reaches_the_webview_under_its_own_stable_code() {
    let cases = [
        (ScreenShareError::NotInCall, "screen_share_not_in_call"),
        (
            ScreenShareError::NoSpeakStanding,
            "screen_share_no_speak_standing",
        ),
        (ScreenShareError::AlreadyLive, "screen_share_already_live"),
        (ScreenShareError::NotLive, "screen_share_not_live"),
        (
            ScreenShareError::AlreadyWatching,
            "screen_share_already_watching",
        ),
        (ScreenShareError::NotWatching, "screen_share_not_watching"),
        (
            ScreenShareError::SharerUnreachable,
            "screen_share_sharer_unreachable",
        ),
        (ScreenShareError::Blocked, "screen_share_blocked"),
        (ScreenShareError::OwnStream, "screen_share_own_stream"),
        (
            ScreenShareError::InvalidSettings,
            "screen_share_invalid_settings",
        ),
        (ScreenShareError::InvalidFrame, "screen_share_invalid_frame"),
    ];
    let mut codes = Vec::new();
    for (error, code) in cases {
        let refusal = CommandError::from(map_screen_share_error(error));
        assert_eq!(
            serde_json::to_value(refusal).unwrap(),
            json!({ "code": code })
        );
        codes.push(code);
    }
    // The desktop's own refusal of a settings file it cannot write.
    let unsaved = CommandError::from(settings_unavailable());
    assert_eq!(
        serde_json::to_value(unsaved).unwrap(),
        json!({ "code": "screen_share_settings_unavailable" })
    );
    codes.push("screen_share_settings_unavailable");
    // And of sound where the platform cannot capture it.
    let silent = CommandError::from(DesktopStateError::ScreenShare(
        ScreenShareErrorKind::SoundUnavailable,
    ));
    assert_eq!(
        serde_json::to_value(silent).unwrap(),
        json!({ "code": "screen_share_sound_unavailable" })
    );
    codes.push("screen_share_sound_unavailable");
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), 13, "every code is its own");
}

#[test]
fn privacy_mode_is_the_relay_only_mode_and_the_upload_stays() {
    let current = RelaySettings {
        help_relay: true,
        privacy_mode: false,
        upload_estimate_bps: 4_000_000,
    };
    for (help_relay, mode, privacy_mode) in [
        (true, EndpointMode::Public, false),
        (false, EndpointMode::Public, false),
        (true, EndpointMode::RelayOnly, true),
        (false, EndpointMode::RelayOnly, true),
        (true, EndpointMode::LocalOnly, false),
    ] {
        assert_eq!(
            relay_settings_for(help_relay, mode, current),
            RelaySettings {
                help_relay,
                privacy_mode,
                upload_estimate_bps: 4_000_000,
            }
        );
    }
}

#[test]
fn help_relay_is_on_by_default_and_kept_per_device() {
    let directory = tempfile::tempdir().unwrap();
    let settings = DesktopScreenShare::open(directory.path());
    assert!(settings.help_relay());

    settings.save(false, PeerVolume::default()).unwrap();
    assert!(!settings.help_relay());
    assert!(!DesktopScreenShare::open(directory.path()).help_relay());

    settings.save(true, PeerVolume::default()).unwrap();
    assert!(DesktopScreenShare::open(directory.path()).help_relay());
    assert_eq!(
        std::fs::read_to_string(directory.path().join(SCREEN_SHARE_SETTINGS_FILE)).unwrap(),
        r#"{"helpRelay":true,"streamVolume":{"gainPercent":100,"muted":false}}"#
    );
}

#[test]
fn a_settings_file_that_says_less_or_nothing_readable_gives_the_defaults() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(SCREEN_SHARE_SETTINGS_FILE);
    for (contents, expected) in [
        ("{}", true),
        (r#"{"helpRelay":false}"#, false),
        (r#"{"helpRelay":"no"}"#, true),
        ("not json", true),
        ("", true),
    ] {
        std::fs::write(&path, contents).unwrap();
        let settings = DesktopScreenShare::open(directory.path());
        assert_eq!(settings.help_relay(), expected, "{contents:?}");
        assert_eq!(settings.stream_volume(), PeerVolume::default());
    }
    // A gain past the most is held to it.
    std::fs::write(
        &path,
        r#"{"streamVolume":{"gainPercent":900,"muted":true}}"#,
    )
    .unwrap();
    assert_eq!(
        DesktopScreenShare::open(directory.path()).stream_volume(),
        PeerVolume {
            gain_percent: 200,
            muted: true,
        }
    );
}

#[test]
fn a_choice_that_cannot_be_saved_is_refused_and_changes_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let settings = DesktopScreenShare::open(&directory.path().join("missing"));
    let quiet = PeerVolume {
        gain_percent: 20,
        muted: false,
    };
    assert_eq!(
        kind_of(settings.save(false, quiet)),
        ScreenShareErrorKind::SettingsUnavailable
    );
    assert!(settings.help_relay());
    assert_eq!(settings.stream_volume(), PeerVolume::default());
}

#[test]
fn the_settings_answer_lists_the_presets_and_no_capture_without_a_guard() {
    let (_directory, state) = open_state();
    let settings = state.screen_share_settings();
    let value = serde_json::to_value(&settings).unwrap();
    assert_eq!(value["helpRelay"], json!(true));
    assert_eq!(value["privacyMode"], json!(false));
    assert_eq!(value["uploadEstimateBps"], json!(6_000_000));
    assert_eq!(
        value["capture"],
        json!("none"),
        "no platform hook is installed, and no native capture, in a test"
    );
    assert_eq!(value["presets"].as_array().unwrap().len(), 12);
    assert_eq!(
        value["streamAudio"],
        json!(false),
        "sound is not offered before the platform said it captures it"
    );
    assert_eq!(
        value["streamVolume"],
        json!({ "gainPercent": 100, "muted": false })
    );
}

#[test]
fn the_stream_volume_is_kept_per_device_and_plays_at_once() {
    let (directory, state) = open_state();
    let answer = state.screen_share_set_stream_volume(150, true).unwrap();
    assert_eq!(
        stream_volume_of(&answer),
        json!({ "gainPercent": 150, "muted": true })
    );
    let applied = PeerVolume {
        gain_percent: 150,
        muted: true,
    };
    assert_eq!(state.app.screen_share().stream_volume(), applied);
    // Past the most is refused, and changes nothing.
    assert_eq!(
        kind_of(state.screen_share_set_stream_volume(201, false)),
        ScreenShareErrorKind::InvalidSettings
    );
    assert_eq!(state.app.screen_share().stream_volume(), applied);
    // The help relay choice stays as it was, and the volume is kept.
    assert!(help_relay_of(&state.screen_share_settings()));
    assert_eq!(
        DesktopScreenShare::open(directory.path()).stream_volume(),
        applied
    );
}

#[test]
fn startup_plays_streams_at_the_saved_volume() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join(SCREEN_SHARE_SETTINGS_FILE),
        r#"{"streamVolume":{"gainPercent":40,"muted":false}}"#,
    )
    .unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    assert_eq!(
        state.app.screen_share().stream_volume(),
        PeerVolume {
            gain_percent: 40,
            muted: false,
        }
    );
    assert_eq!(
        stream_volume_of(&state.screen_share_settings()),
        json!({ "gainPercent": 40, "muted": false })
    );
}

#[tokio::test]
async fn sound_is_refused_until_the_platform_said_it_captures_it() {
    let (_directory, state) = open_state();
    let sink: SharerSink = Arc::new(|_| true);
    // The first ask starts the platform's probe and answers no.
    assert_eq!(
        kind_of(
            state
                .screen_share_start(TrackDto::Screen, settings_with_sound(), sink)
                .await
        ),
        ScreenShareErrorKind::SoundUnavailable
    );
    assert!(
        state.app.screen_share().state().live.is_empty(),
        "the share never went live"
    );
    // Outside a share, turning sound on reaches hub-app, which is in no
    // call: nothing is captured for nothing.
    assert_eq!(
        kind_of(
            state
                .screen_share_update(TrackDto::Screen, settings_with_sound())
                .await
        ),
        ScreenShareErrorKind::NotInCall
    );
}

#[tokio::test]
async fn saving_help_relay_answers_with_it_and_reaches_hub_app() {
    let (directory, state) = open_state();
    let answer = state.screen_share_set_help_relay(false).await.unwrap();
    assert!(!help_relay_of(&answer));
    assert!(!help_relay_of(&state.screen_share_settings()));
    let relay = state.app.screen_share().relay_settings();
    assert!(!relay.help_relay);
    assert!(!relay.privacy_mode);
    assert_eq!(relay.upload_estimate_bps, 6_000_000);
    assert!(!DesktopScreenShare::open(directory.path()).help_relay());

    state.screen_share_set_help_relay(true).await.unwrap();
    assert!(state.app.screen_share().relay_settings().help_relay);
}

#[tokio::test]
async fn startup_applies_the_saved_choice_to_hub_app() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join(SCREEN_SHARE_SETTINGS_FILE),
        r#"{"helpRelay":false}"#,
    )
    .unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    assert!(
        state.app.screen_share().relay_settings().help_relay,
        "not applied yet"
    );
    assert!(
        !help_relay_of(&state.screen_share_settings()),
        "the answer is the saved choice"
    );

    state.apply_screen_share_relay_settings().await;
    assert!(!state.app.screen_share().relay_settings().help_relay);
}

#[tokio::test]
async fn without_a_call_commands_are_refused_as_not_in_a_call_or_not_watching() {
    let (_directory, state) = open_state();
    let sink: SharerSink = Arc::new(|_| true);
    assert_eq!(
        kind_of(
            state
                .screen_share_start(TrackDto::Screen, settings_input(), sink)
                .await
        ),
        ScreenShareErrorKind::NotInCall
    );
    assert_eq!(
        kind_of(
            state
                .screen_share_update(TrackDto::Screen, settings_input())
                .await
        ),
        ScreenShareErrorKind::NotInCall
    );
    assert_eq!(
        kind_of(state.screen_share_stop(TrackDto::Screen).await),
        ScreenShareErrorKind::NotInCall
    );
    let viewer_sink: ViewerSink = Arc::new(|_| true);
    assert_eq!(
        kind_of(
            state
                .screen_share_watch(peer(), &[CodecDto::H264Annexb], 3, viewer_sink, false)
                .await
        ),
        ScreenShareErrorKind::NotInCall
    );
    assert!(
        lock(&state.screen_share.watch).is_empty(),
        "no watch is held"
    );
    assert!(
        lock(&state.screen_share.publish).is_empty(),
        "no share is held"
    );
    assert_eq!(
        kind_of(state.screen_share_watch_video(7, false).await),
        ScreenShareErrorKind::NotWatching
    );
    assert_eq!(
        kind_of(state.screen_share_request_keyframe(7).await),
        ScreenShareErrorKind::NotWatching
    );
    assert_eq!(
        kind_of(state.screen_share_unwatch(7).await),
        ScreenShareErrorKind::NotWatching
    );
    assert_eq!(state.screen_share_lock_stop().await, LockStopped::default());
}

#[tokio::test]
async fn a_locked_app_starts_neither_a_share_nor_a_watch_nor_a_capture() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state
        .create_account_with_password(Some("share lock password".to_owned()))
        .await
        .unwrap();
    let status = serde_json::to_value(state.app_lock().unwrap()).unwrap();
    assert_eq!(status["locked"], json!(true));

    let sink: SharerSink = Arc::new(|_| true);
    assert_app_locked(
        state
            .screen_share_start(TrackDto::Screen, settings_input(), sink)
            .await,
    );
    let viewer_sink: ViewerSink = Arc::new(|_| true);
    assert_app_locked(
        state
            .screen_share_watch(peer(), &[CodecDto::H264Annexb], 3, viewer_sink, false)
            .await,
    );
    assert_app_locked(state.screen_share_arm_capture());
    assert!(
        lock(&state.screen_share.publish).is_empty(),
        "no share is held"
    );
    assert!(
        lock(&state.screen_share.watch).is_empty(),
        "no watch is held"
    );

    // The lock is no lasting refusal: the password brings the commands back,
    // and the call they then meet is another matter.
    state
        .app_unlock("share lock password".to_owned())
        .await
        .unwrap();
    state.screen_share_arm_capture().unwrap();
    let sink: SharerSink = Arc::new(|_| true);
    assert_eq!(
        kind_of(
            state
                .screen_share_start(TrackDto::Screen, settings_input(), sink)
                .await
        ),
        ScreenShareErrorKind::NotInCall
    );
}

#[tokio::test]
async fn a_start_or_watch_with_a_malformed_request_is_refused_before_hub_app_hears_of_it() {
    let (_directory, state) = open_state();
    let mut input = json!({
        "quality": { "resolution": "p1080", "frameRate": 24 },
        "stream": {
            "codec": "vp8", "width": 1280, "height": 720, "fps": 24, "audio": false
        }
    });
    let odd_rate: ShareSettingsInput = serde_json::from_value(input.clone()).unwrap();
    let sink: SharerSink = Arc::new(|_| true);
    assert_eq!(
        kind_of(
            state
                .screen_share_start(TrackDto::Screen, odd_rate, sink)
                .await
        ),
        ScreenShareErrorKind::InvalidSettings,
        "a frame rate outside the presets is not asked of hub-app"
    );

    input["quality"]["frameRate"] = json!(30);
    input["stream"]["width"] = json!(0);
    let no_width: ShareSettingsInput = serde_json::from_value(input).unwrap();
    assert_eq!(
        kind_of(state.screen_share_update(TrackDto::Screen, no_width).await),
        ScreenShareErrorKind::InvalidSettings,
        "hub-app checks the sizes"
    );

    let bad_peer: StreamPeerDto =
        serde_json::from_value(json!({ "accountId": "xyz", "deviceId": "cd".repeat(32) })).unwrap();
    let viewer_sink: ViewerSink = Arc::new(|_| true);
    assert!(matches!(
        state
            .screen_share_watch(bad_peer, &[CodecDto::Vp8], 1, viewer_sink, false)
            .await,
        Err(DesktopStateError::InvalidAccountId)
    ));
}

#[test]
fn a_batch_answers_one_outcome_per_record_in_order() {
    let (_directory, state) = open_state();
    hold_share(&state, 5);
    let stale = frame_message(4, 1, true, &[1]);
    let delta = frame_message(5, 1, false, &[2]);
    let outcomes = state
        .screen_share_push_frames(&encode_frame_batch(0, &[(0, &stale), (0, &delta)]))
        .unwrap();
    assert_eq!(
        outcomes,
        [PushOutcomeDto::Stale, PushOutcomeDto::Dropped],
        "a frame of another share is stale; the gate turns the delta back"
    );
}

#[test]
fn a_batch_with_a_bad_record_is_refused_whole() {
    let (_directory, state) = open_state();
    hold_share(&state, 5);
    let good = frame_message(5, 1, true, &[1]);
    let mut torn = frame_message(5, 2, false, &[2]);
    torn.truncate(10);
    assert_eq!(
        kind_of(state.screen_share_push_frames(&encode_frame_batch(0, &[(0, &good), (0, &torn)],))),
        ScreenShareErrorKind::InvalidFrame
    );
    // Nothing of the batch was admitted: the good frame did not move the gate.
    assert_eq!(
        kind_of(push_one(&state, &frame_message(5, 1, true, &[1]))),
        ScreenShareErrorKind::NotInCall
    );
}

#[test]
fn a_message_that_is_no_frame_is_refused() {
    let (_directory, state) = open_state();
    hold_share(&state, 5);
    let mut torn = frame_message(5, 1, true, &[1]);
    torn.truncate(20);
    for message in [Vec::new(), vec![1, 2, 3], torn] {
        assert_eq!(
            kind_of(push_one(&state, &message)),
            ScreenShareErrorKind::InvalidFrame
        );
    }
    // A header with an empty payload is a frame message; the share refuses it.
    assert_eq!(
        kind_of(push_one(&state, &frame_message(5, 1, true, &[]))),
        ScreenShareErrorKind::InvalidFrame
    );
}

#[test]
fn starting_and_stopping_one_track_leaves_the_other_slot_and_gate_alone() {
    let (_directory, state) = open_state();
    hold_track(&state, hub_app::TrackKind::SCREEN, 5);
    // The screen's chain is open: a keyframe went through.
    assert_eq!(
        kind_of(push_one(&state, &frame_message(5, 1, true, &[1]))),
        ScreenShareErrorKind::NotInCall
    );
    // The camera starts beside it, and its own keyframe does not disturb the
    // screen's gate.
    hold_track(&state, hub_app::TrackKind::CAMERA, 6);
    let camera = FrameHeader {
        keyframe: true,
        codec: AudioCodecProfile::H264_ANNEXB,
        track: hub_app::TrackKind::CAMERA,
        encoding: 0,
        temporal: 0,
        generation: 6,
        sequence: 1,
        timestamp_us: 0,
        capture_unix_us: 0,
    }
    .message(&[2]);
    assert_eq!(
        kind_of(push_one(&state, &camera)),
        ScreenShareErrorKind::NotInCall
    );
    // The camera stops: the screen's slot, and the place its gate holds,
    // stay.
    assert!(
        state
            .screen_share
            .finish_publication(hub_app::TrackKind::CAMERA, 6)
    );
    assert!(
        !state
            .screen_share
            .finish_publication(hub_app::TrackKind::CAMERA, 6)
    );
    assert_eq!(
        kind_of(push_one(&state, &frame_message(5, 2, true, &[3]))),
        ScreenShareErrorKind::NotInCall,
        "the screen's slot and gate are still the live ones"
    );
    assert!(
        state
            .screen_share
            .finish_publication(hub_app::TrackKind::SCREEN, 5)
    );
    assert!(lock(&state.screen_share.publish).is_empty());
}

#[test]
fn frames_of_no_share_or_another_share_are_stale() {
    let (_directory, state) = open_state();
    let message = frame_message(5, 1, true, &[1, 2, 3]);
    assert_eq!(push_one(&state, &message).unwrap(), PushOutcomeDto::Stale);

    hold_share(&state, 6);
    assert_eq!(push_one(&state, &message).unwrap(), PushOutcomeDto::Stale);
}

#[test]
fn a_frame_the_share_cannot_take_holds_back_the_frames_up_to_a_keyframe() {
    let (_directory, state) = open_state();
    hold_share(&state, 5);
    // A delta before any keyframe is turned back at the gate.
    assert_eq!(
        push_one(&state, &frame_message(5, 1, false, &[1])).unwrap(),
        PushOutcomeDto::Dropped
    );
    // A keyframe passes the gate; this device is in no call, so hub-app says so.
    assert_eq!(
        kind_of(push_one(&state, &frame_message(5, 2, true, &[1]))),
        ScreenShareErrorKind::NotInCall
    );
    // The gate turned to the next keyframe, so the deltas after it wait.
    assert_eq!(
        push_one(&state, &frame_message(5, 3, false, &[1])).unwrap(),
        PushOutcomeDto::Dropped
    );
    // A frame that is not newer is turned back too.
    assert_eq!(
        push_one(&state, &frame_message(5, 3, true, &[1])).unwrap(),
        PushOutcomeDto::Dropped
    );
    assert_eq!(
        kind_of(push_one(&state, &frame_message(5, 4, true, &[1]))),
        ScreenShareErrorKind::NotInCall
    );
}

#[test]
fn a_share_and_a_watch_are_emptied_only_by_their_own_number() {
    let (_directory, state) = open_state();
    hold_share(&state, 5);
    assert!(
        !state
            .screen_share
            .finish_publication(hub_app::TrackKind::SCREEN, 6)
    );
    assert!(
        state
            .screen_share
            .finish_publication(hub_app::TrackKind::SCREEN, 5)
    );
    assert!(
        !state
            .screen_share
            .finish_publication(hub_app::TrackKind::SCREEN, 5)
    );
    assert!(lock(&state.screen_share.publish).is_empty());

    let _held = hold_watch(&state, 7);
    assert!(
        !state.screen_share.finish_watch(8, 8),
        "a replaced watch's end"
    );
    assert!(state.screen_share.finish_watch(7, 7));
    assert!(lock(&state.screen_share.watch).is_empty());
}

#[test]
fn the_webviews_frame_count_reaches_the_watch_it_names_only() {
    let (_directory, state) = open_state();
    let (view, _cancel) = hold_watch(&state, 7);
    let (other, _other_cancel) = hold_watch(&state, 8);
    state.screen_share_ack_frames(7, 10);
    assert_eq!(*view.borrow(), 10);
    state.screen_share_ack_frames(8, 99);
    assert_eq!(*other.borrow(), 99);
    state.screen_share_ack_frames(7, 3);
    assert_eq!(*view.borrow(), 10);
    state.screen_share_ack_frames(7, 11);
    assert_eq!(*view.borrow(), 11);
    assert_eq!(*other.borrow(), 99);

    assert!(state.screen_share.finish_watch(7, 7));
    state.screen_share_ack_frames(7, 50);
    assert_eq!(*view.borrow(), 11, "a watch that is over hears nothing");
}

#[tokio::test]
async fn stopping_a_watch_empties_its_slot_and_stops_its_forwarder() {
    let (_directory, state) = open_state();
    let (_view, cancel) = hold_watch(&state, 7);
    // This device watches nothing in hub-app, so it says so; the slot is gone
    // all the same and the forwarder was told to stop.
    assert_eq!(
        kind_of(state.screen_share_unwatch(7).await),
        ScreenShareErrorKind::NotInCall
    );
    assert!(lock(&state.screen_share.watch).is_empty());
    timeout(Duration::from_secs(1), cancel.notified())
        .await
        .expect("the forwarder was told to stop");
}

#[test]
fn streamers_of_a_channel_are_asked_by_hex_ids() {
    let (_directory, state) = open_state();
    let answer = state
        .screen_share_streamers("11".repeat(32), "22".repeat(32))
        .unwrap();
    assert_eq!(
        serde_json::to_value(answer).unwrap(),
        json!({ "streamers": [] })
    );
    assert!(matches!(
        state.screen_share_streamers("not-an-id".to_owned(), "22".repeat(32)),
        Err(DesktopStateError::Scoped(_))
    ));
    assert!(matches!(
        state.screen_share_streamers("11".repeat(32), "22".to_owned()),
        Err(DesktopStateError::Scoped(_))
    ));
}

#[test]
fn the_state_of_an_idle_device_is_empty() {
    let (_directory, state) = open_state();
    assert_eq!(
        serde_json::to_value(state.screen_share_state()).unwrap(),
        json!({ "live": null, "watching": null, "streams": [] })
    );
}

#[test]
fn arming_the_capture_lets_one_capture_through() {
    let (_directory, state) = open_state();
    let gate = state.screen_share_capture_gate();
    assert!(!gate.take(Instant::now()), "nobody armed it");

    state.screen_share_arm_capture().unwrap();
    assert!(gate.take(Instant::now()));
    assert!(!gate.take(Instant::now()), "one arming, one capture");

    state.screen_share_arm_capture().unwrap();
    state.screen_share_disarm_capture();
    assert!(
        !gate.take(Instant::now()),
        "a settled request takes it back"
    );
}

#[tokio::test]
async fn camera_slots_isolate_stale_completion_and_lock_cancellation() {
    let (_directory, state) = open_state();
    let (_first, cancel_first) = hold_watch(&state, 7);
    let (_second, cancel_second) = hold_watch(&state, 8);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&seen);
    let screen = Arc::clone(&state.screen_share);
    lock(&state.screen_share.watch).get_mut(&7).unwrap().sink = Arc::new(move |event| {
        assert!(lock(&screen.watch).is_empty());
        lock(&kept).push(event);
        true
    });
    assert!(!state.screen_share.finish_watch(7, 6));
    assert_eq!(state.screen_share.watch_id(7).unwrap(), 7);
    state.screen_share_lock_stop().await;
    assert!(lock(&state.screen_share.watch).is_empty());
    assert_eq!(
        *lock(&seen),
        [ViewerMessage::Event(ViewerEventDto::ended(
            WatchEnd::AppLocked
        ),)]
    );
    for cancel in [cancel_first, cancel_second] {
        timeout(Duration::from_secs(1), cancel.notified())
            .await
            .unwrap();
    }
}

fn accepted_watch(id: u64, _camera: bool) -> (WatchSession, mpsc::Sender<ViewerEvent>) {
    let (events, receiver) = mpsc::channel(64);
    let info = forward::tests::info(7);
    events.try_send(ViewerEvent::Info(info)).unwrap();
    let sharer = hub_app::StreamPeer {
        account_id: hub_core::ids::AccountId::from_bytes([id as u8; 32]),
        device_id: hub_core::ids::DeviceId::from_bytes([id as u8; 32]),
    };
    (
        WatchSession {
            id,
            sharer,
            events: receiver,
        },
        events,
    )
}

async fn send_frames(events: &mpsc::Sender<ViewerEvent>, count: u64) {
    for sequence in 0..count {
        events
            .send(forward::tests::frame(sequence, sequence == 0))
            .await
            .unwrap();
    }
}

async fn frames_reach(seen: &Mutex<Vec<ViewerMessage>>, count: usize) {
    timeout(Duration::from_secs(1), async {
        while forward::tests::frames_seen(seen) < count {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn stale_completions_and_retired_cancellation_preserve_newer_frames_and_acks() {
    use forward::MAX_FRAMES_IN_FLIGHT;
    // An ended screen/camera can publish late; a retired forwarder can still be cancelling.
    for (old_camera, retired) in [(false, false), (true, false), (false, true)] {
        let (_directory, state) = open_state();
        let (old, old_events) = accepted_watch(1, old_camera);
        let (new, new_events) = accepted_watch(2, false);
        let (sink, seen) = forward::tests::recording_sink(100);
        let old_cancel;
        if retired {
            state
                .attach_watch(old, 11, Arc::new(|_| true), false)
                .unwrap();
            old_cancel = Arc::clone(&lock(&state.screen_share.watch)[&11].cancel);
            state.screen_share.finish_watch(11, 1);
            state.attach_watch(new, 22, sink, false).unwrap();
            old_cancel.notify_one();
        } else {
            old_events
                .try_send(ViewerEvent::Ended(WatchEnd::Stopped))
                .unwrap();
            state.attach_watch(new, 22, sink, false).unwrap();
            state
                .attach_watch(old, 11, Arc::new(|_| true), false)
                .unwrap();
            old_cancel = Arc::clone(&lock(&state.screen_share.watch)[&11].cancel);
        }
        timeout(Duration::from_secs(1), old_events.closed())
            .await
            .unwrap();
        assert_eq!(state.screen_share.watch_id(22).unwrap(), 2);
        assert!(!new_events.is_closed());
        for result in [
            state.screen_share_watch_video(11, false).await,
            state.screen_share_request_keyframe(11).await,
            state.screen_share_unwatch(11).await,
        ] {
            assert_eq!(kind_of(result), ScreenShareErrorKind::NotWatching);
        }
        assert!(
            timeout(Duration::from_millis(10), old_cancel.notified())
                .await
                .is_err()
        );
        send_frames(&new_events, MAX_FRAMES_IN_FLIGHT + 2).await;
        frames_reach(&seen, MAX_FRAMES_IN_FLIGHT as usize).await;
        state.screen_share_ack_frames(11, 99);
        state.screen_share_ack_frames(22, MAX_FRAMES_IN_FLIGHT);
        frames_reach(&seen, MAX_FRAMES_IN_FLIGHT as usize + 2).await;
        new_events
            .try_send(ViewerEvent::Ended(WatchEnd::Stopped))
            .unwrap();
        timeout(Duration::from_secs(1), new_events.closed())
            .await
            .unwrap();
        assert!(lock(&state.screen_share.watch).is_empty());
    }
}

/// An app lock never keeps showing the user's screen: the webview's share
/// slot goes, and a frame pushed after the lock is stale.
#[tokio::test]
async fn a_lock_ends_a_webview_share_and_its_frames_go_stale() {
    let (_directory, state) = open_state();
    hold_share(&state, 5);
    state.screen_share_lock_stop().await;
    assert!(lock(&state.screen_share.publish).is_empty());
    assert_eq!(
        push_one(&state, &frame_message(5, 1, true, b"frame")).unwrap(),
        PushOutcomeDto::Stale
    );
}
