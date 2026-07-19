use hub_audio::SAMPLE_RATE_HZ;
use hub_audio_platform::{MonoResampler, ResamplerError};

#[test]
fn capture_and_playback_resamplers_remain_bounded() {
    let mut capture = MonoResampler::capture_to_hub(44_100).unwrap();
    let input = vec![0.25; capture.input_frames_next()];
    let output = capture.process(&input).unwrap();
    assert!(!output.is_empty());
    assert!(output.len() < 600);
    assert_eq!(capture.output_rate_hz(), SAMPLE_RATE_HZ);

    let mut playback = MonoResampler::hub_to_playback(44_100).unwrap();
    let input = vec![0.25; playback.input_frames_next()];
    let output = playback.process(&input).unwrap();
    assert!(!output.is_empty());
    assert!(output.len() < 600);
    assert_eq!(playback.input_rate_hz(), SAMPLE_RATE_HZ);
}

#[test]
fn resampler_rejects_wrong_chunk_and_excess_clock_drift() {
    let mut resampler = MonoResampler::capture_to_hub(48_000).unwrap();
    let expected = resampler.input_frames_next();
    assert_eq!(
        resampler.process(&vec![0.0; expected - 1]),
        Err(ResamplerError::InputFrames {
            expected,
            actual: expected - 1,
        })
    );
    assert_eq!(
        resampler.set_clock_drift(1.03),
        Err(ResamplerError::ClockDrift)
    );
    resampler.set_clock_drift(1.001).unwrap();
}
