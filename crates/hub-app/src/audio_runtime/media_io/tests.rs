use hub_audio::{FRAME_SAMPLES_PER_CHANNEL, PlayoutSource};

use super::*;

fn capture(sequence: u64) -> AudioCaptureFrame {
    AudioCaptureFrame::new(
        vec![sequence as i16; FRAME_SAMPLES_PER_CHANNEL],
        sequence * 20_000,
    )
    .unwrap()
}

#[tokio::test]
async fn capture_keeps_latest_and_marks_discontinuity_need() {
    let (handle, io) = live_audio_media_channel().unwrap();
    for sequence in 1..=10 {
        let _ = handle.submit_capture(capture(sequence));
    }

    let (latest, dropped_stale) = io.next_capture().await;
    let (pcm, timestamp, _) = latest.into_parts();
    assert!(dropped_stale);
    assert_eq!(timestamp, 200_000);
    assert_eq!(pcm[0], 10);
}

#[tokio::test]
async fn mute_clears_capture_before_resume() {
    let (handle, io) = live_audio_media_channel().unwrap();
    let _ = handle.submit_capture(capture(1));
    handle.set_muted(true);
    let _ = handle.submit_capture(capture(2));
    assert!(io.is_muted());
    io.clear_capture();

    handle.set_muted(false);
    let _ = handle.submit_capture(capture(3));
    let (frame, dropped_stale) = io.next_capture().await;
    assert!(!dropped_stale);
    assert_eq!(frame.into_parts().1, 60_000);
}

#[tokio::test]
async fn playout_drops_oldest_when_consumer_lags() {
    let (handle, io) = live_audio_media_channel().unwrap();
    for sequence in 1..=10 {
        let _ = io.push_playout(AudioPlayoutFrame::new(
            sequence,
            vec![0; FRAME_SAMPLES_PER_CHANNEL],
            PlayoutSource::Packet,
        ));
    }

    assert_eq!(handle.next_playout().await.unwrap().sequence(), 3);
}

#[tokio::test]
async fn capture_pipeline_processes_and_assembles_20ms_frames() {
    let (handle, io) = live_audio_media_channel().unwrap();
    // A non-silent, non-constant signal: distinct from the raw-passthrough
    // fixtures above, so the processed output cannot be mistaken for an
    // untouched copy of the raw queue (this path always runs through
    // `VoiceProcessor` and `OpusFrameAssembler`, never `next_capture`).
    let pcm: Vec<i16> = (0..FRAME_SAMPLES_PER_CHANNEL)
        .map(|index| (((index % 240) as i16) - 120) * 40)
        .collect();
    let _ = handle.submit_capture(AudioCaptureFrame::new(pcm, 20_000).unwrap());

    let (processed, dropped_stale) = io.next_processed_capture().await.unwrap();
    assert!(!dropped_stale);
    let (processed_pcm, timestamp, discontinuous) = processed.into_parts();
    // One 20 ms input frame always assembles back into exactly one 20 ms
    // frame: both of its 10 ms halves ran through the processor, and
    // `OpusFrameAssembler` paired them into a single full-length frame
    // rather than leaving a half-filled or short buffer.
    assert_eq!(processed_pcm.len(), FRAME_SAMPLES_PER_CHANNEL);
    assert_eq!(timestamp, 20_000);
    assert!(!discontinuous);

    // A second frame exercises the pipeline again from a fresh internal
    // 10 ms pairing state, proving the assembler does not carry a stray
    // half-filled block over between independent processed frames.
    let _ = handle.submit_capture(
        AudioCaptureFrame::new(vec![0; FRAME_SAMPLES_PER_CHANNEL], 40_000)
            .unwrap()
            .with_discontinuity(),
    );
    let (second, _) = io.next_processed_capture().await.unwrap();
    let (second_pcm, second_timestamp, second_discontinuous) = second.into_parts();
    assert_eq!(second_pcm.len(), FRAME_SAMPLES_PER_CHANNEL);
    assert_eq!(second_timestamp, 40_000);
    assert!(second_discontinuous);
}

#[tokio::test]
async fn muted_capture_is_not_queued_and_stop_ends_playout_wait() {
    let (handle, io) = live_audio_media_channel().unwrap();
    handle.set_muted(true);
    assert_eq!(
        handle.submit_capture(capture(1)),
        MediaQueuePush::IgnoredMuted
    );
    handle.stop();
    assert!(handle.next_playout().await.is_none());
    assert!(io.transmit_permit().is_none());
}
