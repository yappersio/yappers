use hub_audio::FRAME_SAMPLES_PER_CHANNEL;
use hub_core::ids::{AccountId, DeviceId};

use super::super::{voice_activity::VOICE_SPEAKING_HOLD, voice_engine::VoiceSpeaker};

use super::*;

fn capture(sequence: u64) -> AudioCaptureFrame {
    AudioCaptureFrame::new(
        vec![sequence as i16; FRAME_SAMPLES_PER_CHANNEL],
        sequence * 20_000,
    )
    .unwrap()
}

#[tokio::test]
async fn capture_backlog_is_encoded_in_order_and_bounded_to_eight_frames() {
    let (handle, io) = live_audio_media_channel();
    let pushes = (1..=10)
        .map(|sequence| handle.submit_capture(capture(sequence)))
        .collect::<Vec<_>>();
    assert!(
        pushes[..8]
            .iter()
            .all(|push| *push == MediaQueuePush::Queued)
    );
    assert!(
        pushes[8..]
            .iter()
            .all(|push| *push == MediaQueuePush::DroppedStale)
    );

    for sequence in 3..=10 {
        let (pcm, timestamp, _) = io.next_capture().await.into_parts();
        assert_eq!(timestamp, sequence * 20_000);
        assert_eq!(pcm[0], sequence as i16);
    }
}

#[tokio::test]
async fn mute_clears_capture_before_resume() {
    let (handle, io) = live_audio_media_channel();
    let _ = handle.submit_capture(capture(1));
    handle.set_muted(true);
    let _ = handle.submit_capture(capture(2));
    assert!(io.is_muted());
    io.clear_capture();

    handle.set_muted(false);
    let _ = handle.submit_capture(capture(3));
    let frame = io.next_capture().await;
    assert_eq!(frame.into_parts().1, 60_000);
}

#[tokio::test]
async fn playout_drops_oldest_when_consumer_lags() {
    let (handle, io) = live_audio_media_channel();
    for sequence in 1..=10 {
        let _ = io.push_playout(AudioPlayoutFrame::new(
            sequence,
            vec![0; FRAME_SAMPLES_PER_CHANNEL],
        ));
    }

    assert_eq!(handle.next_playout().await.unwrap().sequence(), 3);
}

#[tokio::test]
async fn deafen_drops_queued_playout_and_is_seen_by_the_session() {
    let (handle, io) = live_audio_media_channel();
    let _ = io.push_playout(AudioPlayoutFrame::new(
        1,
        vec![0; FRAME_SAMPLES_PER_CHANNEL],
    ));
    handle.set_deafened(true);
    assert!(io.is_deafened());
    assert!(handle.try_next_playout().is_none());
    assert!(!io.is_muted(), "deafen leaves sending to mute");

    handle.set_deafened(false);
    assert!(!handle.is_deafened());
}

#[tokio::test]
async fn muted_capture_is_not_queued_and_stop_ends_playout_wait() {
    let (handle, io) = live_audio_media_channel();
    handle.set_muted(true);
    assert_eq!(
        handle.submit_capture(capture(1)),
        MediaQueuePush::IgnoredMuted
    );
    handle.stop();
    assert!(handle.next_playout().await.is_none());
    assert!(io.transmit_permit().is_none());
}

#[test]
fn receive_totals_sum_reports_and_keep_the_worst_jitter() {
    let (handle, io) = live_audio_media_channel();
    let report = |received_frames, lost_frames, jitter_ms| hub_audio::ReceiverReport {
        transport_epoch: 1,
        highest_sequence: 0,
        received_frames,
        lost_frames,
        late_frames: 1,
        jitter_ms,
        queue_frames: 0,
        send_pressure_drops: 0,
        rtt_ms: 0,
        interval_ms: 1_000,
    };
    {
        let sink = io.receive_totals();
        let mut totals = sink.lock().unwrap();
        totals.observe(report(50, 2, 30));
        totals.observe(report(48, 0, 12));
    }

    assert_eq!(
        handle.receive_totals(),
        VoiceReceiveTotals {
            received_frames: 98,
            lost_frames: 2,
            late_frames: 2,
            max_jitter_ms: 30,
        }
    );
}

/// A DM call reads who speaks from beside its handle: this device and the
/// link's remote sender, each for the hold after its last voiced frame,
/// this device never while muted, and a start of speaking wakes the reader.
#[tokio::test(start_paused = true)]
async fn the_handle_tells_who_speaks_and_wakes_its_reader_when_someone_starts() {
    let (handle, io) = live_audio_media_channel();
    assert_eq!(handle.speaking(), MediaSpeaking::default());

    let start = Instant::now();
    let speaker = VoiceSpeaker {
        account_id: AccountId::from_bytes([1; 32]),
        device_id: DeviceId::from_bytes([1; 32]),
    };
    io.activity().voiced(speaker, start);
    handle.speaking_changed().await;
    assert_eq!(
        handle.speaking(),
        MediaSpeaking {
            local: false,
            remote: true,
            stops_at: Some(start + VOICE_SPEAKING_HOLD),
        }
    );

    tokio::time::advance(VOICE_SPEAKING_HOLD / 2).await;
    io.activity().voiced_local(Instant::now());
    handle.speaking_changed().await;
    assert_eq!(
        handle.speaking(),
        MediaSpeaking {
            local: true,
            remote: true,
            stops_at: Some(start + VOICE_SPEAKING_HOLD),
        },
        "the first speaker to stop counts"
    );

    handle.set_muted(true);
    handle.speaking_changed().await;
    assert!(
        !handle.speaking().local,
        "muting ends this device's speaking"
    );
    tokio::time::advance(VOICE_SPEAKING_HOLD).await;
    assert_eq!(handle.speaking(), MediaSpeaking::default());
}

#[test]
fn call_capture_clock_survives_a_worker_restart_and_a_lost_discontinuity() {
    use hub_audio::{JitterBuffer, JitterPush, MediaBinding, MediaDatagram};
    let (handle, _io) = live_audio_media_channel();
    let binding = MediaBinding {
        session_id: [1; 16],
        transport_epoch: 1,
    };
    let mut receiver = JitterBuffer::new(binding);
    let packet = |sequence, timestamp| MediaDatagram {
        binding,
        sequence,
        capture_timestamp_us: timestamp,
        flags: 0,
        payload: vec![1],
    };
    // The first worker runs long enough that resetting its clock would go backwards.
    for _ in 0..500 {
        handle.next_capture_timestamp_us();
    }
    assert_eq!(
        receiver.push(packet(0, handle.next_capture_timestamp_us())),
        Ok(JitterPush::Queued)
    );
    // The replacement worker's first (discontinuous) frame is lost on the network.
    handle.next_capture_timestamp_us();
    assert_eq!(
        receiver.push(packet(2, handle.next_capture_timestamp_us())),
        Ok(JitterPush::Queued)
    );
    assert_eq!(
        receiver.push(packet(3, handle.next_capture_timestamp_us())),
        Ok(JitterPush::Queued)
    );
}
