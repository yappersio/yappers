use hub_audio::FRAME_SAMPLES_PER_CHANNEL;
use hub_audio_platform::{AudioPipelineError, DesktopAudioPipeline};

#[test]
fn pipeline_resamples_capture_and_playout_in_bounded_frames() {
    let mut pipeline = DesktopAudioPipeline::new(44_100, 44_100).unwrap();
    for _ in 0..4 {
        pipeline.push_capture(&vec![0.25; 480]).unwrap();
    }
    let mut capture = pipeline.next_capture_frame().unwrap();
    while let Some(next) = pipeline.next_capture_frame() {
        capture = next;
    }
    assert_eq!(capture.len(), FRAME_SAMPLES_PER_CHANNEL);
    assert!(capture.iter().any(|sample| *sample > 0));

    pipeline.queue_playout(&capture).unwrap();
    let playback = pipeline.drain_playback(2_000);
    assert!(!playback.is_empty());
    assert!(playback.len() < 1_000);
}

#[test]
fn pipeline_rejects_bad_playout_and_bounds_large_capture_burst() {
    let mut pipeline = DesktopAudioPipeline::new(48_000, 48_000).unwrap();
    assert_eq!(
        pipeline.queue_playout(&[0; 10]),
        Err(AudioPipelineError::PlayoutSamples(10))
    );
    pipeline.push_capture(&vec![0.5; 48_000]).unwrap();
    assert!(pipeline.report().capture_samples_dropped > 0);
    let mut frames = 0;
    while pipeline.next_capture_frame().is_some() {
        frames += 1;
    }
    assert!(frames <= 8);
}

#[test]
fn clearing_capture_discards_pre_mute_audio() {
    let mut pipeline = DesktopAudioPipeline::new(48_000, 48_000).unwrap();
    pipeline.push_capture(&vec![0.5; 960]).unwrap();
    pipeline.clear_capture();
    assert!(pipeline.next_capture_frame().is_none());
}
