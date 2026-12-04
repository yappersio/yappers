//! The intensive run's wave schedule: from the seed, a calm warm-up, then
//! waves of network trouble each followed by a calm period in which recovery
//! is measured, until the activity window ends. The kinds rotate through
//! `intensive.wave_kinds`; each wave draws its parameters here so the same
//! seed gives the same `intensive-plan.json`. Which devices a wave takes is
//! decided when it starts (from the devices online then, seeded by the wave).

use serde::Serialize;

use crate::{config::IntensiveConfig, prng::Rng};

/// One planned wave; times are offsets into the activity window, in ms.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WavePlan {
    pub id: String,
    pub kind: String,
    pub start_ms: u64,
    pub end_ms: u64,
    /// The calm after it, where its recovery is measured, ends here.
    pub calm_end_ms: u64,
    /// Share of the live devices it takes (device-level kinds).
    pub share: f64,
    pub delay_ms: u64,
    pub jitter_ms: u64,
    pub loss_pct: f64,
    pub loss_burst: u32,
    pub rate_kbps: u64,
    /// Link flaps: each drop's length and the gap between drops, in ms.
    pub flap_down_ms: (u64, u64),
    pub flap_gap_ms: (u64, u64),
    /// Clock skew in ms (signed; within `ALLOWED_CLOCK_SKEW_MS`).
    pub skew_ms: i64,
}

impl WavePlan {
    /// Whether the wave sets the impairment profile.
    #[must_use]
    pub fn impairs(&self) -> bool {
        self.delay_ms > 0 || self.jitter_ms > 0 || self.loss_pct > 0.0 || self.rate_kbps > 0
    }

    /// Whether the wave drops links (deny switches).
    #[must_use]
    pub fn flaps(&self) -> bool {
        self.flap_down_ms.1 > 0
    }

    /// A jitter-only wave: delay and jitter, no loss, no cap, no flaps. The
    /// voice rule "bitrate does not drop on jitter alone" is read in these.
    #[must_use]
    pub fn jitter_only(&self) -> bool {
        self.jitter_ms > 0 && self.loss_pct <= 0.0 && self.rate_kbps == 0 && !self.flaps()
    }
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntensivePlan {
    pub seed: u64,
    pub activity_ms: u64,
    pub warmup_ms: u64,
    pub waves: Vec<WavePlan>,
}

/// The schedule for a window of `activity_ms`.
#[must_use]
pub fn generate(config: &IntensiveConfig, seed: u64, activity_ms: u64) -> IntensivePlan {
    let mut rng = Rng::stream(seed, "intensive-waves");
    let warmup_ms = config.warmup_s * 1_000;
    let mut waves = Vec::new();
    let mut at = warmup_ms;
    let kinds: Vec<&str> = if config.wave_kinds.is_empty() {
        vec!["latency"]
    } else {
        config.wave_kinds.iter().map(String::as_str).collect()
    };
    let mut index = 0_usize;
    loop {
        let length = rng.range(config.wave_min_s, config.wave_max_s.max(config.wave_min_s)) * 1_000;
        let calm = rng.range(config.calm_min_s, config.calm_max_s.max(config.calm_min_s)) * 1_000;
        // A wave needs its calm inside the window, so its recovery is measured.
        if at + length + calm > activity_ms {
            break;
        }
        let kind = kinds[index % kinds.len()];
        let mut wave = WavePlan {
            id: format!("w{:02}", index + 1),
            kind: kind.to_owned(),
            start_ms: at,
            end_ms: at + length,
            calm_end_ms: at + length + calm,
            share: config.wave_device_share,
            ..WavePlan::default()
        };
        shape(&mut wave, &mut rng);
        waves.push(wave);
        at += length + calm;
        index += 1;
    }
    IntensivePlan {
        seed,
        activity_ms,
        warmup_ms,
        waves,
    }
}

fn shape(wave: &mut WavePlan, rng: &mut Rng) {
    let flaps = |wave: &mut WavePlan, rng: &mut Rng| {
        let low = rng.range(5, 10) * 1_000;
        wave.flap_down_ms = (low, rng.range(15, 30) * 1_000);
        wave.flap_gap_ms = (20_000, rng.range(40, 60) * 1_000);
    };
    match wave.kind.as_str() {
        "latency" => {
            wave.delay_ms = rng.range(150, 400);
            wave.jitter_ms = rng.range(50, 200);
        }
        "jitter" => {
            wave.delay_ms = 10;
            wave.jitter_ms = rng.range(120, 300);
        }
        "loss" => {
            wave.delay_ms = 30;
            wave.loss_pct = rng.range(5, 20) as f64;
            wave.loss_burst = u32::try_from(rng.range(2, 6)).unwrap_or(3);
        }
        "bandwidth" => {
            wave.rate_kbps = rng.range(48, 128);
            wave.delay_ms = 40;
        }
        "link_flap" => flaps(wave, rng),
        "mixed" => {
            wave.delay_ms = rng.range(100, 250);
            wave.jitter_ms = rng.range(50, 150);
            wave.loss_pct = rng.range(3, 10) as f64;
            wave.loss_burst = 3;
            flaps(wave, rng);
        }
        "clock_skew" => {
            // Within ALLOWED_CLOCK_SKEW_MS (5 minutes), either way.
            let magnitude = i64::try_from(rng.range(30, 240)).unwrap_or(60) * 1_000;
            wave.skew_ms = if rng.chance(0.5) {
                magnitude
            } else {
                -magnitude
            };
        }
        // `relay_outage`, `mailbox_outage`, `network_change`: no parameters.
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_hours_hold_every_kind_with_calm_after_each_and_the_same_seed_repeats() {
        let config = IntensiveConfig::for_duration(7_200);
        let plan = generate(&config, 7, 7_200_000);
        assert_eq!(plan.warmup_ms, 600_000);
        assert!(
            plan.waves.len() >= config.wave_kinds.len(),
            "{}",
            plan.waves.len()
        );
        let mut previous_end = plan.warmup_ms;
        for wave in &plan.waves {
            assert!(wave.start_ms >= previous_end);
            assert!(wave.end_ms > wave.start_ms && wave.calm_end_ms > wave.end_ms);
            assert!(wave.calm_end_ms <= plan.activity_ms);
            previous_end = wave.calm_end_ms;
        }
        for kind in &config.wave_kinds {
            assert!(plan.waves.iter().any(|wave| &wave.kind == kind), "{kind}");
        }
        let skew = plan
            .waves
            .iter()
            .find(|wave| wave.kind == "clock_skew")
            .unwrap();
        assert!(skew.skew_ms.unsigned_abs() <= hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
        assert!(plan.waves.iter().any(WavePlan::jitter_only));
        let again = generate(&config, 7, 7_200_000);
        assert_eq!(
            serde_json::to_string(&plan).unwrap(),
            serde_json::to_string(&again).unwrap()
        );
    }

    #[test]
    fn the_ten_minute_smoke_still_has_waves() {
        let config = IntensiveConfig::for_duration(600);
        let plan = generate(&config, 1, 600_000);
        assert!(plan.waves.len() >= 4, "{}", plan.waves.len());
        assert!(plan.waves.last().unwrap().calm_end_ms <= 600_000);
    }
}
