use std::time::Duration;

use hub_core::wire::AudioCodecProfile;
use serde_json::json;
use tokio::time::timeout;

use super::frame::encode_frame_batch;
use super::*;
use crate::command_error::CommandError;
use crate::state::AppLockErrorKind;

#[test]
fn a_chat_lock_refuses_a_new_control_grant() {
    // The lock already ended control; it must never start another grant.
    assert!(control_answer_blocked(true, true));
    assert!(!control_answer_blocked(true, false));
    assert!(!control_answer_blocked(false, true));
}

fn open_state() -> (tempfile::TempDir, DesktopState) {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    (directory, state)
}

fn settings_input() -> ShareSettingsInput {
    serde_json::from_value(json!({
        "quality": { "resolution": "p1080", "frameRate": 30, "bestFor": "motion" },
        "stream": {
            "codec": "h264_annexb", "width": 1920, "height": 1080, "fps": 30, "audio": false, "low": false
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
        "quality": { "resolution": "p1080", "frameRate": 30, "bestFor": "motion" },
        "stream": {
            "codec": "h264_annexb", "width": 1920, "height": 1080, "fps": 30, "audio": true, "low": false
        }
    }))
    .unwrap()
}

/// The stream volume the settings answer holds.
fn stream_volume_of(settings: &ScreenShareSettingsResponse) -> serde_json::Value {
    serde_json::to_value(settings).unwrap()["streamVolume"].clone()
}

fn hold_subscription(
    state: &DesktopState,
    subscription: u32,
) -> (Arc<Mutex<Vec<u32>>>, Arc<Notify>) {
    let ended = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&ended);
    let sink: ViewerSink = Arc::new(move |subscription, message| {
        if matches!(message, ViewerMessage::Event(ViewerEventDto::Ended { .. })) {
            lock(&kept).push(subscription);
        }
        true
    });
    let cancel = Arc::new(Notify::new());
    lock(&state.screen_share.watch).insert(
        subscription,
        WatchSlot {
            id: u64::from(subscription),
            sink,
            cancel: Arc::clone(&cancel),
            ask: hub_app::WatchAsk::MAIN,
        },
    );
    (ended, cancel)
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
        r#"{"value":{"helpRelay":true,"nativeCapture":true,"streamVolume":{"gainPercent":100,"muted":false}},"version":1}"#
    );
}

#[test]
fn the_built_in_capture_switch_is_on_by_default_and_kept_per_device() {
    let directory = tempfile::tempdir().unwrap();
    let settings = DesktopScreenShare::open(directory.path());
    assert!(settings.native_capture());
    settings
        .native_capture
        .store(false, std::sync::atomic::Ordering::Release);
    settings.save(true, PeerVolume::default()).unwrap();
    let reopened = DesktopScreenShare::open(directory.path());
    assert!(!reopened.native_capture());
    assert!(reopened.help_relay(), "the other settings are kept");
    // No native capture in the unit tests: there is no switch to show.
    assert_eq!(reopened.native_capture_switch(), None);
}

/// `contents` in the versioned settings envelope every settings file carries; anything that is
/// not a JSON object is written as it is, as a damaged file would be.
fn versioned(contents: &str) -> String {
    if contents.starts_with('{') {
        format!(r#"{{"version":1,"value":{contents}}}"#)
    } else {
        contents.to_owned()
    }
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
        std::fs::write(&path, versioned(contents)).unwrap();
        let settings = DesktopScreenShare::open(directory.path());
        assert_eq!(settings.help_relay(), expected, "{contents:?}");
        assert_eq!(settings.stream_volume(), PeerVolume::default());
    }
    // A gain past the most is held to it.
    std::fs::write(
        &path,
        versioned(r#"{"streamVolume":{"gainPercent":900,"muted":true}}"#),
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
        versioned(r#"{"streamVolume":{"gainPercent":40,"muted":false}}"#),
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
        versioned(r#"{"helpRelay":false}"#),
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
    state.screen_share_open_frames(Arc::new(|_| true)).await;
    assert_eq!(
        kind_of(
            state
                .screen_share_subscribe(
                    peer(),
                    TrackDto::Screen,
                    WatchWantInput {
                        encoding: Some(0),
                        max_temporal: 0,
                        max_height: 0,
                    },
                    &[CodecDto::H264Annexb],
                    0,
                )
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
        kind_of(
            state
                .screen_share_set_subscription(
                    7,
                    WatchWantInput {
                        encoding: None,
                        max_temporal: 0,
                        max_height: 0,
                    },
                )
                .await
        ),
        ScreenShareErrorKind::NotWatching
    );
    assert_eq!(
        kind_of(state.screen_share_request_keyframe(7).await),
        ScreenShareErrorKind::NotWatching
    );
    assert_eq!(
        kind_of(state.screen_share_unsubscribe(7).await),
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
    state.screen_share_open_frames(Arc::new(|_| true)).await;
    assert_app_locked(
        state
            .screen_share_subscribe(
                peer(),
                TrackDto::Screen,
                WatchWantInput {
                    encoding: Some(0),
                    max_temporal: 0,
                    max_height: 0,
                },
                &[CodecDto::H264Annexb],
                0,
            )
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
        "quality": { "resolution": "p1080", "frameRate": 24, "bestFor": "motion" },
        "stream": {
            "codec": "vp8", "width": 1280, "height": 720, "fps": 24, "audio": false, "low": false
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
    assert!(matches!(
        state
            .screen_share_subscribe(
                bad_peer,
                TrackDto::Screen,
                WatchWantInput {
                    encoding: Some(0),
                    max_temporal: 0,
                    max_height: 0,
                },
                &[CodecDto::Vp8],
                0,
            )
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

    let (_ended, _cancel) = hold_subscription(&state, 7);
    assert!(
        !state.screen_share.finish_watch(8, 8),
        "a replaced watch's end"
    );
    assert!(state.screen_share.finish_watch(7, 7));
    assert!(lock(&state.screen_share.watch).is_empty());
}

#[tokio::test]
async fn unsubscribing_empties_its_slot_and_stops_its_forwarder() {
    let (_directory, state) = open_state();
    let (_ended, cancel) = hold_subscription(&state, 7);
    // This device watches nothing in hub-app, so it says so; the slot is gone
    // all the same and the forwarder was told to stop.
    assert_eq!(
        kind_of(state.screen_share_unsubscribe(7).await),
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
        json!({ "live": [], "watching": [], "streams": [] })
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
async fn a_lock_ends_every_subscription_of_every_track() {
    let (_directory, state) = open_state();
    let (ended, cancel_screen) = hold_subscription(&state, 7);
    let (ended_camera, cancel_camera) = hold_subscription(&state, 8);
    lock(&state.screen_share.watch).get_mut(&7).unwrap().ask = hub_app::WatchAsk::MAIN;
    state.screen_share_lock_stop().await;
    assert!(lock(&state.screen_share.watch).is_empty());
    assert_eq!(*lock(&ended), [7]);
    assert_eq!(*lock(&ended_camera), [8]);
    for cancel in [cancel_screen, cancel_camera] {
        timeout(Duration::from_secs(1), cancel.notified())
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn opening_the_frames_channel_again_ends_the_old_subscriptions() {
    let (_directory, state) = open_state();
    let (_ended, cancel) = hold_subscription(&state, 3);
    state.screen_share_open_frames(Arc::new(|_| true)).await;
    assert!(lock(&state.screen_share.watch).is_empty());
    timeout(Duration::from_secs(1), cancel.notified())
        .await
        .expect("the old subscription's forwarder was told to stop");
    assert!(
        lock(&state.screen_share.frames).is_some(),
        "the new channel is open"
    );
}

#[test]
fn a_want_outside_its_bounds_is_refused() {
    let want = |encoding: Option<u8>, max_temporal: u8, max_height: u16| {
        serde_json::from_value::<WatchWantInput>(json!({
            "encoding": encoding, "maxTemporal": max_temporal, "maxHeight": max_height
        }))
        .unwrap()
    };
    assert!(want(Some(0), 0, 720).into_hub(0).is_ok());
    assert!(want(None, 2, 4_096).into_hub(0).is_ok());
    for bad in [
        want(Some(2), 0, 720),
        want(Some(0), 3, 720),
        want(Some(0), 0, 4_097),
    ] {
        assert!(matches!(
            bad.into_hub(0),
            Err(DesktopStateError::ScreenShare(
                ScreenShareErrorKind::InvalidSettings
            ))
        ));
    }
    assert!(
        serde_json::from_value::<WatchWantInput>(json!({
            "encoding": 0, "maxTemporal": 0, "maxHeight": 0, "extra": 1
        }))
        .is_err(),
        "a want has exactly its keys"
    );
}

#[test]
fn a_stats_line_is_numbers_and_closed_words_only() {
    let stats = |key: &str, value: serde_json::Value| {
        let mut json = json!({
            "track": "screen", "encoding": 0, "captureFps": 30, "encodeFps": 30,
            "encodeMs": 8, "bitrateBps": 2_500_000, "keyframes": 12, "droppedFrames": 3,
            "deliveredWidth": 1920, "deliveredHeight": 1080,
            "askedWidth": 1920, "askedHeight": 1080,
            "droppedEncoderQueue": 1, "droppedPipeline": 1, "droppedHost": 1,
            "bitsPerPixel": 0.08,
            "receivedFps": 30, "decodedFps": 30, "delayMs": 120, "frozenMs": 0,
            "frozenCount": 0, "path": "direct",
            "keyframesAsked": 2, "keyframesAnswered": 2, "keyframeWaitMs": 640,
            "decoderErrors": 1, "droppedDecode": 4, "droppedBatches": 1, "rewatches": 1
        });
        json[key] = value;
        serde_json::from_value::<MediaStatsInput>(json).unwrap()
    };
    stats("track", json!("screen")).validate().unwrap();
    stats("track", json!("camera")).validate().unwrap();
    for (key, value) in [
        ("encoding", json!(2)),
        ("captureFps", json!(241)),
        ("encodeFps", json!(241)),
        ("encodeMs", json!(60_001)),
        ("bitrateBps", json!(100_000_001)),
        ("keyframes", json!(1_000_001)),
        ("droppedFrames", json!(1_000_001)),
        ("deliveredWidth", json!(0)),
        ("deliveredHeight", json!(4_097)),
        ("askedWidth", json!(0)),
        ("askedHeight", json!(4_097)),
        ("droppedEncoderQueue", json!(1_000_001)),
        ("droppedPipeline", json!(1_000_001)),
        ("droppedHost", json!(1_000_001)),
        ("bitsPerPixel", json!(101.0)),
        ("receivedFps", json!(241)),
        ("decodedFps", json!(241)),
        ("delayMs", json!(3_600_001)),
        ("frozenMs", json!(3_600_001)),
        ("keyframesAsked", json!(1_000_001)),
        ("keyframesAnswered", json!(1_000_001)),
        ("keyframeWaitMs", json!(3_600_001)),
        ("decoderErrors", json!(1_000_001)),
        ("droppedDecode", json!(1_000_001)),
        ("droppedBatches", json!(1_000_001)),
        ("rewatches", json!(1_000_001)),
    ] {
        assert!(matches!(
            stats(key, value).validate(),
            Err(DesktopStateError::ScreenShare(
                ScreenShareErrorKind::InvalidStats
            ))
        ));
    }
    let mut bad_path = json!({
        "track": "screen", "encoding": null, "captureFps": 0, "encodeFps": 0, "encodeMs": 0,
        "bitrateBps": 0, "keyframes": 0, "droppedFrames": 0,
        "deliveredWidth": null, "deliveredHeight": null,
        "askedWidth": 1, "askedHeight": 1,
        "droppedEncoderQueue": 0, "droppedPipeline": 0, "droppedHost": 0,
        "bitsPerPixel": 0.0,
        "receivedFps": 0, "decodedFps": 0,
        "delayMs": 0, "frozenMs": 0, "frozenCount": 0, "path": "somewhere"
    });
    assert!(serde_json::from_value::<MediaStatsInput>(bad_path.take()).is_err());
    let mut with_text = json!({
        "track": "screen", "encoding": null, "captureFps": 0, "encodeFps": 0, "encodeMs": 0,
        "bitrateBps": 0, "keyframes": 0, "droppedFrames": 0,
        "deliveredWidth": null, "deliveredHeight": null,
        "askedWidth": 1, "askedHeight": 1,
        "droppedEncoderQueue": 0, "droppedPipeline": 0, "droppedHost": 0,
        "bitsPerPixel": 0.0,
        "receivedFps": 0, "decodedFps": 0,
        "delayMs": 0, "frozenMs": 0, "frozenCount": 0, "path": null, "note": "hello"
    });
    assert!(serde_json::from_value::<MediaStatsInput>(with_text.clone()).is_err());
    with_text.as_object_mut().unwrap().remove("note");
    assert!(serde_json::from_value::<MediaStatsInput>(with_text).is_ok());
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

/// A record past the video frame bound is refused before any gate or share
/// sees it, whatever its position in the batch.
#[test]
fn a_pushed_frame_past_the_video_bound_is_refused_whole() {
    let (_directory, state) = open_state();
    hold_share(&state, 7);
    let oversized = vec![1_u8; VIDEO_FRAME_MAX_BYTES + 1];
    let message = frame_message(7, 1, true, &oversized);
    assert_eq!(
        kind_of(push_one(&state, &message)),
        ScreenShareErrorKind::InvalidFrame
    );
}

#[tokio::test]
async fn a_locked_app_still_takes_control_away() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state
        .create_account_with_password(Some("control lock password".to_owned()))
        .await
        .unwrap();
    let status = serde_json::to_value(state.app_lock().unwrap()).unwrap();
    assert_eq!(status["locked"], json!(true));
    // Both only take power away; the lock list allows them, so the lock
    // itself never refuses them. What they meet next is another matter.
    for result in [
        state.screen_share_revoke_control(peer()).await,
        state.screen_share_release_control(0).await,
    ] {
        assert!(
            !matches!(
                result,
                Err(DesktopStateError::AppLock(AppLockErrorKind::Locked))
            ),
            "{result:?}"
        );
    }
}
