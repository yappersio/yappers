//! Synthetic signals and a synthetic room for the echo bench: nothing here is a recording.

use std::f32::consts::TAU;

pub(super) const RATE: usize = 48_000;

/// A small deterministic generator (xorshift), so every run hears the same.
pub(super) struct Noise(u32);

impl Noise {
    pub(super) fn new(seed: u32) -> Self {
        Self(seed.max(1))
    }

    /// Uniform in `-1.0..1.0`.
    pub(super) fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
    }

    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (self.next() * 0.5 + 0.5) * (high - low)
    }
}

/// A two-pole resonator: one formant.
#[derive(Default)]
struct Formant {
    y1: f32,
    y2: f32,
}

impl Formant {
    fn run(&mut self, x: f32, hz: f32, bandwidth: f32) -> f32 {
        let r = (-std::f32::consts::PI * bandwidth / RATE as f32).exp();
        let y =
            (1.0 - r) * x + 2.0 * r * (TAU * hz / RATE as f32).cos() * self.y1 - r * r * self.y2;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// Speech-like sound: voiced syllables of a gliding pitch through three moving formants, noisy
/// consonants between them, gaps between words and pauses between phrases.
pub(super) fn speech(seconds: f32, pitch_hz: f32, seed: u32) -> Vec<f32> {
    const VOWELS: [[f32; 3]; 6] = [
        [730.0, 1_090.0, 2_440.0],
        [270.0, 2_290.0, 3_010.0],
        [300.0, 870.0, 2_240.0],
        [530.0, 1_840.0, 2_480.0],
        [570.0, 840.0, 2_410.0],
        [440.0, 1_020.0, 2_240.0],
    ];
    let total = (seconds * RATE as f32) as usize;
    let mut noise = Noise::new(seed);
    let mut out = Vec::with_capacity(total);
    let mut formants: [Formant; 3] = Default::default();
    let mut phase = 0.0_f32;
    let mut vowel = VOWELS[0];
    while out.len() < total {
        for _ in 0..noise.between(2.0, 6.0) as usize {
            for _ in 0..noise.between(1.0, 4.0) as usize {
                // The consonant.
                let length = (noise.between(0.03, 0.08) * RATE as f32) as usize;
                let loud = noise.between(0.05, 0.25);
                let mut last = 0.0;
                for index in 0..length {
                    let white = noise.next();
                    let shape = (std::f32::consts::PI * index as f32 / length as f32).sin();
                    out.push((white - last) * 0.5 * loud * shape);
                    last = white;
                }
                // The vowel, gliding from the last one.
                let length = (noise.between(0.09, 0.24) * RATE as f32) as usize;
                let next = VOWELS[(noise.between(0.0, 5.99)) as usize];
                let pitch = pitch_hz * noise.between(0.85, 1.25);
                let glide = noise.between(-0.15, 0.1);
                let loud = noise.between(0.6, 1.0);
                for index in 0..length {
                    let at = index as f32 / length as f32;
                    phase += pitch * (1.0 + glide * at) / RATE as f32;
                    let pulse = if phase >= 1.0 {
                        phase -= 1.0;
                        12.0
                    } else {
                        0.0
                    };
                    let source = pulse + noise.next() * 0.05;
                    let move_to = (at * 3.0).min(1.0);
                    let mut voice = 0.0;
                    for (index, formant) in formants.iter_mut().enumerate() {
                        let hz = vowel[index] + (next[index] - vowel[index]) * move_to;
                        voice += formant.run(source, hz, 70.0 + 40.0 * index as f32)
                            / (1.0 + index as f32 * 0.6);
                    }
                    let shape = (at * 12.0).min(1.0).min((1.0 - at) * 8.0);
                    out.push(voice * loud * shape);
                }
                vowel = next;
            }
            out.resize(
                out.len() + (noise.between(0.04, 0.12) * RATE as f32) as usize,
                0.0,
            );
        }
        out.resize(
            out.len() + (noise.between(0.25, 0.7) * RATE as f32) as usize,
            0.0,
        );
    }
    out.truncate(total);
    out
}

/// Music-like sound: four chords of decaying harmonic notes, a bass, a beat and a hiss.
pub(super) fn music(seconds: f32, seed: u32) -> Vec<f32> {
    const CHORDS: [[f32; 3]; 4] = [
        [220.0, 277.2, 329.6],
        [196.0, 246.9, 293.7],
        [174.6, 220.0, 261.6],
        [164.8, 207.7, 246.9],
    ];
    let mut noise = Noise::new(seed);
    (0..(seconds * RATE as f32) as usize)
        .map(|index| {
            let t = index as f32 / RATE as f32;
            let chord = CHORDS[(t / 2.0) as usize % 4];
            let strike = t % 0.5;
            let ring = (-strike * 3.0).exp();
            let mut tone = 0.0;
            for (note, hz) in chord.iter().enumerate() {
                for harmonic in 1..=8_u8 {
                    let h = f32::from(harmonic);
                    let detune = 1.0 + 0.0007 * note as f32;
                    tone += (TAU * hz * detune * h * t).sin() / (h * h.sqrt()) * ring;
                }
            }
            let bass = (TAU * chord[0] * 0.5 * t).sin() * 0.8;
            let kick = (TAU * 60.0 * strike).sin() * (-strike * 25.0).exp() * 1.5;
            let hat = noise.next() * (-(t % 0.25) * 60.0).exp() * 0.6;
            tone * 0.6 + bass + kick + hat
        })
        .collect()
}

/// Scales `signal` so its loud parts (20 ms frames within 25 dB of the loudest) sit at `dbfs`.
pub(super) fn level(signal: &mut [f32], dbfs: f32) {
    let powers: Vec<f32> = signal
        .chunks(960)
        .map(|chunk| chunk.iter().map(|x| x * x).sum::<f32>() / chunk.len() as f32)
        .collect();
    let floor = powers.iter().copied().fold(0.0, f32::max) * 10.0_f32.powf(-2.5);
    let loud: Vec<f32> = powers.into_iter().filter(|&power| power > floor).collect();
    let rms = (loud.iter().sum::<f32>() / loud.len().max(1) as f32).sqrt();
    let gain = 10.0_f32.powf(dbfs / 20.0) / rms.max(1e-9);
    for sample in signal {
        *sample = (*sample * gain).clamp(-0.98, 0.98);
    }
}

/// A small room as a laptop's own microphone hears its speakers: a strong direct path, a few
/// early reflections and a tail that falls 60 dB in `rt60` seconds. Its energy sums to one.
pub(super) fn room(rt60: f32, seed: u32) -> Vec<f32> {
    let mut noise = Noise::new(seed);
    let length = (rt60 * 0.5 * RATE as f32) as usize;
    let mut taps = vec![0.0_f32; length];
    for (index, tap) in taps.iter_mut().enumerate().skip(40) {
        let t = index as f32 / RATE as f32;
        *tap = noise.next() * 0.05 * (-6.9 * t / rt60).exp();
    }
    // The speaker's own colour: the direct path is a short band-limited pulse, not one sample.
    for (offset, value) in [0.25, 0.7, 1.0, 0.45, -0.2, -0.3, -0.12, 0.05]
        .into_iter()
        .enumerate()
    {
        taps[30 + offset] += value;
    }
    for _ in 0..12 {
        let at = noise.between(80.0, 900.0) as usize;
        taps[at] += noise.next() * 0.35 * (1.0 - at as f32 / 1_200.0);
    }
    let energy: f32 = taps.iter().map(|x| x * x).sum::<f32>().sqrt();
    for tap in &mut taps {
        *tap /= energy;
    }
    taps
}

/// Mean power of `samples`.
pub(super) fn power(samples: &[f32]) -> f64 {
    samples
        .iter()
        .map(|&x| f64::from(x) * f64::from(x))
        .sum::<f64>()
        / samples.len().max(1) as f64
}

pub(super) fn db(power: f64) -> f64 {
    10.0 * power.max(1e-12).log10()
}
