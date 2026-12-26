//! The echo canceller's reference as the devices hand it over, and what a call's log says of the
//! canceller.
//!
//! A reference is compared with the microphone and thrown away: it is never encoded, sent, stored
//! or logged, and its `Debug` says its length alone.

use crate::{EchoStats, PROCESSING_BLOCK_SAMPLES};

/// What the speakers played while one capture frame was recorded.
#[derive(Clone, Eq, PartialEq)]
pub struct EchoReference {
    pcm: Vec<i16>,
    system: bool,
    dropped: u32,
}

impl EchoReference {
    /// `pcm` at 48 kHz mono, whole 10 ms blocks (a rest is left out); none when nothing was
    /// played since the last frame. `system`: it is the whole system's output, not this app's
    /// alone. `dropped`: the blocks left out before it, whose capture was lost.
    #[must_use]
    pub fn new(mut pcm: Vec<i16>, system: bool, dropped: u32) -> Self {
        pcm.truncate(pcm.len() / PROCESSING_BLOCK_SAMPLES * PROCESSING_BLOCK_SAMPLES);
        Self {
            pcm,
            system,
            dropped,
        }
    }

    pub(crate) fn blocks(&self) -> std::slice::ChunksExact<'_, i16> {
        self.pcm.chunks_exact(PROCESSING_BLOCK_SAMPLES)
    }

    /// Whether it is the whole system's output.
    #[must_use]
    pub const fn is_system(&self) -> bool {
        self.system
    }

    /// Its samples.
    #[must_use]
    pub fn pcm(&self) -> &[i16] {
        &self.pcm
    }

    /// The blocks left out before it.
    #[must_use]
    pub const fn dropped(&self) -> u32 {
        self.dropped
    }
}

impl std::fmt::Debug for EchoReference {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EchoReference")
            .field("samples", &self.pcm.len())
            .field("system", &self.system)
            .field("dropped", &self.dropped)
            .finish()
    }
}

/// How the echo canceller did since the last report: levels, counts and AEC3's own figures.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EchoReport {
    /// Capture frames processed.
    pub frames: u32,
    /// Of them in percent: with a reference that carried sound, and with the whole system's
    /// output as reference.
    pub reference_percent: u8,
    pub system_percent: u8,
    /// 10 ms reference blocks that were missing for a capture block, and dropped unused.
    pub missing_blocks: u32,
    pub dropped_blocks: u32,
    /// AEC3's figures, the losses averaged over the frames with a sounding reference and the
    /// delay as it stands; `None` when no reference ever sounded.
    pub canceller: Option<EchoStats>,
    /// The microphone's and the processed level while the reference sounded, in dBFS.
    pub echo_in_dbfs: Option<f32>,
    pub echo_out_dbfs: Option<f32>,
    /// What the chain added to a voice while the reference was silent, in dB: AGC2's gain less
    /// what the noise suppression took. Sonora does not tell AGC2's gain itself.
    pub voice_gain_db: Option<f32>,
}

/// A reference frame counts as sounding above this mean square, about -60 dBFS.
const SOUNDING: f32 = 1e-6;
/// A microphone frame counts as a voice above this mean square, about -45 dBFS.
const VOICED: f32 = 3.2e-5;

/// Sums what [`EchoReport`] says; plain arithmetic on the audio path.
#[derive(Debug, Default)]
pub(crate) struct EchoMeter {
    frames: u32,
    sounding: u32,
    system: u32,
    missing: u32,
    dropped: u32,
    return_loss: f32,
    enhancement: f32,
    counted: u32,
    delay_ms: i32,
    echo_in: f64,
    echo_out: f64,
    voice_in: f64,
    voice_out: f64,
}

impl EchoMeter {
    /// Whether a reference of this mean square counts as sounding.
    pub(crate) fn sounds(mean_square: f32) -> bool {
        mean_square > SOUNDING
    }

    pub(crate) fn drop_blocks(&mut self, blocks: u32) {
        self.dropped = self.dropped.saturating_add(blocks);
    }

    pub(crate) fn miss_blocks(&mut self, blocks: u32) {
        self.missing = self.missing.saturating_add(blocks);
    }

    /// Counts one frame: the mean squares of its reference, of the microphone and of what left.
    pub(crate) fn frame(
        &mut self,
        reference: f32,
        system: bool,
        microphone: f32,
        processed: f32,
        stats: Option<EchoStats>,
    ) {
        self.frames = self.frames.saturating_add(1);
        self.system = self.system.saturating_add(u32::from(system));
        if Self::sounds(reference) {
            self.sounding = self.sounding.saturating_add(1);
            self.echo_in += f64::from(microphone);
            self.echo_out += f64::from(processed);
            if let Some(stats) = stats {
                self.counted += 1;
                self.return_loss += stats.return_loss_db;
                self.enhancement += stats.enhancement_db;
                self.delay_ms = stats.delay_ms;
            }
        } else if microphone > VOICED {
            self.voice_in += f64::from(microphone);
            self.voice_out += f64::from(processed);
        }
    }

    /// The report since the last one, and starts the next; `None` when no frame came.
    pub(crate) fn take(&mut self) -> Option<EchoReport> {
        let meter = std::mem::take(self);
        if meter.frames == 0 {
            return None;
        }
        let percent = |count: u32| {
            u8::try_from(u64::from(count) * 100 / u64::from(meter.frames)).unwrap_or(100)
        };
        let dbfs =
            |sum: f64| (meter.sounding > 0).then(|| decibels(sum / f64::from(meter.sounding)));
        Some(EchoReport {
            frames: meter.frames,
            reference_percent: percent(meter.sounding),
            system_percent: percent(meter.system),
            missing_blocks: meter.missing,
            dropped_blocks: meter.dropped,
            canceller: (meter.counted > 0).then(|| EchoStats {
                return_loss_db: meter.return_loss / meter.counted as f32,
                enhancement_db: meter.enhancement / meter.counted as f32,
                delay_ms: meter.delay_ms,
            }),
            echo_in_dbfs: dbfs(meter.echo_in),
            echo_out_dbfs: dbfs(meter.echo_out),
            voice_gain_db: (meter.voice_in > 0.0)
                .then(|| decibels(meter.voice_out / meter.voice_in)),
        })
    }
}

/// `power` in dB, no lower than -100.
fn decibels(power: f64) -> f32 {
    (10.0 * power.max(1e-10).log10()) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reference_keeps_whole_blocks_and_never_prints_its_samples() {
        let reference = EchoReference::new(vec![12_345; PROCESSING_BLOCK_SAMPLES * 2 + 7], true, 1);
        assert_eq!(reference.blocks().count(), 2);
        assert_eq!(reference.pcm().len(), PROCESSING_BLOCK_SAMPLES * 2);
        let printed = format!("{reference:?}");
        assert!(!printed.contains("12345"), "{printed}");
    }

    #[test]
    fn the_report_splits_echo_from_voice_and_starts_over() {
        let mut meter = EchoMeter::default();
        assert_eq!(meter.take(), None);
        let stats = EchoStats {
            return_loss_db: 6.0,
            enhancement_db: 20.0,
            delay_ms: 40,
        };
        for _ in 0..30 {
            meter.frame(0.01, true, 0.001, 0.000_001, Some(stats));
        }
        for _ in 0..10 {
            meter.frame(0.0, false, 0.001, 0.01, Some(stats));
        }
        meter.miss_blocks(3);
        meter.drop_blocks(2);
        let report = meter.take().unwrap();
        assert_eq!(report.frames, 40);
        assert_eq!((report.reference_percent, report.system_percent), (75, 75));
        assert_eq!((report.missing_blocks, report.dropped_blocks), (3, 2));
        let canceller = report.canceller.unwrap();
        assert!((canceller.return_loss_db - 6.0).abs() < 0.01);
        assert!((canceller.enhancement_db - 20.0).abs() < 0.01);
        assert_eq!(canceller.delay_ms, 40);
        assert!((report.echo_in_dbfs.unwrap() + 30.0).abs() < 0.1);
        assert!((report.echo_out_dbfs.unwrap() + 60.0).abs() < 0.1);
        assert!((report.voice_gain_db.unwrap() - 10.0).abs() < 0.1);
        assert_eq!(meter.take(), None, "taken once");
    }
}
