//! Deterministic trace harness: the same encoded frames, under the same seeded network trace
//! (delay, jitter, spikes, random and bursty loss), played by the receiver's playout, tick by
//! tick on a simulated clock. No sockets and no wall clock, so every run of a scenario is
//! identical and two builds can be compared frame for frame.
//!
//! Writes, per scenario, `<out>/<scenario>/out.wav` (what played) and `ref.wav`, and prints one
//! JSON line per scenario with the tick counts; `_targets/audio-lab/align.py` scores the WAVs.
//!
//! Usage: `trace_ab --ref <48k mono pcm16 wav> --out <dir> [--seconds <n>] [--bitrate <bps>]
//!         [--fec on|off] [--red on|off] [--scenario <name>]...`

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use hub_audio::{
    DecodedPlayout, EncoderSettings, FRAME_SAMPLES_PER_CHANNEL, LiveEncoder, MediaBinding,
    MediaDatagram, NetEqPlayout, PlayoutSource,
};

const FRAME_US: u64 = 20_000;

/// One network trace, as `_targets/audio-lab/reflector.py` models it (FIFO release order).
#[derive(Clone, Copy, Debug)]
struct Scenario {
    name: &'static str,
    seed: u64,
    delay_ms: f64,
    jitter_ms: f64,
    normal: bool,
    spike_every_ms: f64,
    spike_len_ms: f64,
    spike_ms: f64,
    loss: f64,
    ge_p_gb: f64,
    ge_p_bg: f64,
    ge_loss_bad: f64,
    /// A heavy tail: with this probability a frame is held back a further 100-150 ms.
    tail: f64,
}

const BASE: Scenario = Scenario {
    name: "",
    seed: 1,
    delay_ms: 60.0,
    jitter_ms: 0.0,
    normal: false,
    spike_every_ms: 0.0,
    spike_len_ms: 0.0,
    spike_ms: 0.0,
    loss: 0.0,
    ge_p_gb: 0.0,
    ge_p_bg: 1.0,
    ge_loss_bad: 0.0,
    tail: 0.0,
};

const SCENARIOS: &[Scenario] = &[
    Scenario {
        name: "clean",
        ..BASE
    },
    Scenario {
        name: "jitter40",
        jitter_ms: 40.0,
        ..BASE
    },
    Scenario {
        name: "jitter80",
        jitter_ms: 80.0,
        ..BASE
    },
    Scenario {
        name: "jitter120",
        jitter_ms: 120.0,
        ..BASE
    },
    // The plan's acceptance trace: 80 ms jitter and a 150 ms spike every second.
    Scenario {
        name: "jitter80-spike150",
        jitter_ms: 80.0,
        spike_every_ms: 1_000.0,
        spike_len_ms: 60.0,
        spike_ms: 150.0,
        ..BASE
    },
    Scenario {
        name: "spikes150",
        jitter_ms: 30.0,
        spike_every_ms: 1_000.0,
        spike_len_ms: 60.0,
        spike_ms: 150.0,
        ..BASE
    },
    Scenario {
        name: "jitter120-spike200",
        jitter_ms: 120.0,
        spike_every_ms: 2_000.0,
        spike_len_ms: 60.0,
        spike_ms: 200.0,
        ..BASE
    },
    Scenario {
        name: "heavytail",
        jitter_ms: 10.0,
        tail: 0.10,
        ..BASE
    },
    Scenario {
        name: "loss5",
        loss: 0.05,
        ..BASE
    },
    Scenario {
        name: "burst",
        ge_p_gb: 0.03,
        ge_p_bg: 0.25,
        ge_loss_bad: 0.9,
        ..BASE
    },
    Scenario {
        name: "argentina",
        delay_ms: 130.0,
        jitter_ms: 60.0,
        spike_every_ms: 2_000.0,
        spike_len_ms: 40.0,
        spike_ms: 200.0,
        loss: 0.02,
        ..BASE
    },
    Scenario {
        name: "wifi",
        seed: 11,
        jitter_ms: 40.0,
        normal: true,
        spike_every_ms: 5_000.0,
        spike_len_ms: 80.0,
        spike_ms: 250.0,
        ge_p_gb: 0.02,
        ge_p_bg: 0.35,
        ge_loss_bad: 0.7,
        ..BASE
    },
];

/// xorshift64*, enough for a reproducible trace.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next_f64(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1_u64 << 53) as f64
    }
    fn gauss(&mut self) -> f64 {
        let u1 = self.next_f64().max(1e-12);
        let u2 = self.next_f64();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }
}

/// Arrival time (us) of every frame sent at `i * 20 ms`, `None` when lost.
fn trace(scenario: &Scenario, frames: usize) -> Vec<Option<u64>> {
    let mut rng = Rng::new(scenario.seed);
    let mut bad = false;
    let mut last_release = 0.0_f64;
    (0..frames)
        .map(|i| {
            let sent_ms = i as f64 * 20.0;
            if scenario.ge_p_gb > 0.0 {
                bad = if bad {
                    rng.next_f64() >= scenario.ge_p_bg
                } else {
                    rng.next_f64() < scenario.ge_p_gb
                };
                if bad && rng.next_f64() < scenario.ge_loss_bad {
                    return None;
                }
            }
            if scenario.loss > 0.0 && rng.next_f64() < scenario.loss {
                return None;
            }
            let mut delay = scenario.delay_ms;
            if scenario.jitter_ms > 0.0 {
                delay += if scenario.normal {
                    (rng.gauss() * scenario.jitter_ms).abs()
                } else {
                    rng.next_f64() * scenario.jitter_ms
                };
            }
            if scenario.spike_every_ms > 0.0
                && sent_ms % scenario.spike_every_ms < scenario.spike_len_ms
            {
                delay += scenario.spike_ms;
            }
            if scenario.tail > 0.0 && rng.next_f64() < scenario.tail {
                delay += 100.0 + rng.next_f64() * 50.0;
            }
            // FIFO: a frame never overtakes the one before it.
            let release = (sent_ms + delay).max(last_release);
            last_release = release;
            Some((release * 1_000.0) as u64)
        })
        .collect()
}

fn read_wav(path: &Path) -> Vec<i16> {
    let bytes = fs::read(path).expect("read reference wav");
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let len = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
        if id == b"data" {
            return bytes[at + 8..(at + 8 + len).min(bytes.len())]
                .chunks_exact(2)
                .map(|s| i16::from_le_bytes([s[0], s[1]]))
                .collect();
        }
        at += 8 + len + (len & 1);
    }
    panic!("no data chunk");
}

fn write_wav(path: &Path, pcm: &[i16]) {
    let data_len = (pcm.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + pcm.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&48_000u32.to_le_bytes());
    out.extend_from_slice(&96_000u32.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for sample in pcm {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    fs::write(path, out).expect("write wav");
}

/// One 20 ms tick of NetEq's playout: its source name and its samples (`None` for silence).
fn play_tick(playout: &mut NetEqPlayout) -> (&'static str, Option<&[i16]>) {
    match playout.pop().expect("playout") {
        DecodedPlayout::Waiting => ("waiting", None),
        DecodedPlayout::Frame { pcm, source } => {
            let name = match source {
                PlayoutSource::Packet => "packet",
                PlayoutSource::Accelerated => "accelerate",
                PlayoutSource::Decelerated => "decelerate",
                PlayoutSource::ComfortNoise => "cng",
                PlayoutSource::Merge => "merge",
                PlayoutSource::Concealed => "expand",
            };
            (name, Some(pcm))
        }
    }
}

/// NetEq's own counters as JSON fields.
fn neteq_stats(playout: &NetEqPlayout) -> String {
    let s = playout.stats();
    format!(
        ",\"concealed_samples\":{},\"silent_concealed_samples\":{},\"fec_packets\":{},\"late_packets\":{},\"max_target_ms\":{},\"final_target_ms\":{}",
        s.concealed_samples,
        s.silent_concealed_samples,
        s.fec_packets_received,
        s.late_packets,
        s.max_target_delay_ms,
        s.target_delay_ms
    )
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut reference = PathBuf::new();
    let mut out = PathBuf::new();
    let mut seconds = 60.0_f64;
    let mut bitrate = 40_000_u32;
    let mut fec = false;
    let mut red = false;
    let mut only = Vec::new();
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .unwrap_or_else(|| panic!("{flag} needs a value"));
        match flag.as_str() {
            "--ref" => reference = value.into(),
            "--out" => out = value.into(),
            "--seconds" => seconds = value.parse().expect("seconds"),
            "--bitrate" => bitrate = value.parse().expect("bitrate"),
            "--fec" => fec = value == "on",
            "--red" => red = value == "on",
            "--scenario" => only.push(value),
            other => panic!("unknown flag {other}"),
        }
    }
    let mut pcm = read_wav(&reference);
    // Loop the clip to the asked length.
    let want =
        (seconds * 48_000.0) as usize / FRAME_SAMPLES_PER_CHANNEL * FRAME_SAMPLES_PER_CHANNEL;
    let clip = pcm.clone();
    while pcm.len() < want {
        pcm.extend_from_slice(&clip);
    }
    pcm.truncate(want);
    let frames = want / FRAME_SAMPLES_PER_CHANNEL;

    // One encode for every scenario: the receivers see the same packets.
    let mut encoder = LiveEncoder::new(EncoderSettings {
        bitrate_bps: bitrate,
        fec,
        packet_loss_percent: if fec { 10 } else { 0 },
    })
    .expect("encoder");
    let binding = MediaBinding {
        session_id: [7; 16],
        transport_epoch: 1,
    };
    let mut suppressed = false;
    let mut previous: Option<Vec<u8>> = None;
    let packets: Vec<Option<MediaDatagram>> = (0..frames)
        .map(|i| {
            let payload = encoder
                .encode(&pcm[i * FRAME_SAMPLES_PER_CHANNEL..(i + 1) * FRAME_SAMPLES_PER_CHANNEL])
                .expect("encode");
            // As the app sends it: the first DTX packet goes out, the rest of the pause does not.
            let silence = payload.len() <= 2;
            if silence && suppressed {
                return None;
            }
            let mut flags = if fec { hub_audio::FLAG_FEC } else { 0 };
            if suppressed {
                flags |= hub_audio::FLAG_DISCONTINUOUS;
            }
            suppressed = silence;
            // As a direct call sends it with RED on: the previous packet rides along.
            let previous_packet =
                std::mem::replace(&mut previous, (!silence).then(|| payload.clone()));
            let payload = match previous_packet.filter(|_| red && !silence) {
                Some(redundant) => match hub_audio::red_payload(&redundant, &payload) {
                    Some(red_payload) => {
                        flags |= hub_audio::FLAG_RED;
                        red_payload
                    }
                    None => payload,
                },
                None => payload,
            };
            Some(MediaDatagram {
                binding,
                flags,
                sequence: i as u64 + 1,
                capture_timestamp_us: (i as u64 + 1) * FRAME_US,
                payload,
            })
        })
        .collect();

    for scenario in SCENARIOS {
        if !only.is_empty() && !only.iter().any(|name| name == scenario.name) {
            continue;
        }
        let arrivals = trace(scenario, frames);
        let mut order: Vec<(u64, usize)> = arrivals
            .iter()
            .enumerate()
            .filter(|(i, _)| packets[*i].is_some())
            .filter_map(|(i, at)| Some(((*at)?, i)))
            .collect();
        order.sort();
        let mut receiver = NetEqPlayout::voice(binding).expect("playout");
        let dir = out.join(scenario.name);
        fs::create_dir_all(&dir).unwrap();
        write_wav(&dir.join("ref.wav"), &pcm);
        let mut played = Vec::with_capacity(pcm.len() + 48_000 * 3);
        let mut counts = BTreeMap::<&str, u64>::new();
        let mut next = 0;
        // Playout ticks 7 ms out of phase with the sender's clock, 3 s of tail.
        let total_ticks = frames + 150;
        for tick in 0..total_ticks {
            let now = tick as u64 * FRAME_US + 7_000;
            while next < order.len() && order[next].0 <= now {
                let index = order[next].1;
                let _ = receiver.push_at(packets[index].as_ref().unwrap(), order[next].0);
                next += 1;
            }
            let (name, samples) = play_tick(&mut receiver);
            *counts.entry(name).or_default() += 1;
            match samples {
                Some(samples) => played.extend_from_slice(samples),
                None => played.extend(std::iter::repeat_n(0, FRAME_SAMPLES_PER_CHANNEL)),
            }
        }
        write_wav(&dir.join("out.wav"), &played);
        let counts_json = counts
            .iter()
            .map(|(k, v)| format!("\"{k}\":{v}"))
            .collect::<Vec<_>>()
            .join(",");
        let lost = arrivals
            .iter()
            .zip(&packets)
            .filter(|(at, packet)| at.is_none() && packet.is_some())
            .count();
        println!(
            "{{\"engine\":\"neteq\",\"scenario\":\"{}\",\"frames\":{frames},\"sent\":{},\"lost_in_network\":{lost},\"ticks\":{{{counts_json}}}{}}}",
            scenario.name,
            packets.iter().filter(|p| p.is_some()).count(),
            neteq_stats(&receiver)
        );
    }
}
