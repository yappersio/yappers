//! The engine's ceiling with no network: `VoiceSender` -> `VoiceReceiver` with every frame
//! delivered at once (arrival = capture), one playout per frame. Writes `<out>/ref.wav` and
//! `<out>/out.wav` so `analyse`-style scoring shows what the codec and DSP alone cost.
//! Usage: codec_ceiling <48k mono pcm16 wav> <out dir> <dsp on|off> <bitrate bps>

use std::{fs, path::Path};

/// Decodes one 20 ms mono packet straight through Opus.
struct OpusDecoder(ropus::Decoder);

impl OpusDecoder {
    fn new() -> Self {
        Self(ropus::Decoder::new(48_000, ropus::Channels::Mono).unwrap())
    }
    fn decode(&mut self, packet: &[u8]) -> Result<Vec<i16>, ()> {
        let mut pcm = vec![0; FRAME_SAMPLES_PER_CHANNEL];
        self.0
            .decode(packet, &mut pcm, ropus::DecodeMode::Normal)
            .map_err(|_| ())?;
        Ok(pcm)
    }
}

use hub_audio::{
    DecodedPlayout, FRAME_SAMPLES_PER_CHANNEL, MediaBinding, VoiceBitrate, VoiceLinkId,
    VoiceProcessingConfig, VoiceReceiver, VoiceSender,
};

fn read_wav(path: &Path) -> Vec<i16> {
    let b = fs::read(path).unwrap();
    let mut at = 12;
    while at + 8 <= b.len() {
        let len = u32::from_le_bytes(b[at + 4..at + 8].try_into().unwrap()) as usize;
        if &b[at..at + 4] == b"data" {
            return b[at + 8..at + 8 + len]
                .chunks_exact(2)
                .map(|s| i16::from_le_bytes([s[0], s[1]]))
                .collect();
        }
        at += 8 + len + (len & 1);
    }
    panic!("no data");
}

fn write_wav(path: &Path, pcm: &[i16]) {
    let n = (pcm.len() * 2) as u32;
    let mut o = Vec::new();
    for part in [
        &b"RIFF"[..],
        &(36 + n).to_le_bytes(),
        b"WAVEfmt ",
        &16u32.to_le_bytes(),
        &1u16.to_le_bytes(),
        &1u16.to_le_bytes(),
        &48_000u32.to_le_bytes(),
        &96_000u32.to_le_bytes(),
        &2u16.to_le_bytes(),
        &16u16.to_le_bytes(),
        b"data",
        &n.to_le_bytes(),
    ] {
        o.extend_from_slice(part);
    }
    for s in pcm {
        o.extend_from_slice(&s.to_le_bytes());
    }
    fs::write(path, o).unwrap();
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let reference = read_wav(Path::new(&a[1]));
    let out_dir = Path::new(&a[2]);
    fs::create_dir_all(out_dir).unwrap();
    let dsp = a[3] == "on";
    let bps: u32 = a[4].parse().unwrap();
    let off = VoiceProcessingConfig {
        echo_cancellation: false,
        noise_suppression: None,
        ai_noise_suppression: false,
        automatic_gain_control: false,
        ..VoiceProcessingConfig::default()
    };
    let binding = MediaBinding {
        session_id: [7; 16],
        transport_epoch: 1,
    };
    let frames = reference.len() / FRAME_SAMPLES_PER_CHANNEL;
    let frame_at =
        |i: usize| &reference[i * FRAME_SAMPLES_PER_CHANNEL..(i + 1) * FRAME_SAMPLES_PER_CHANNEL];
    let save = |out: &[i16], label: &str| {
        write_wav(
            &out_dir.join("ref.wav"),
            &reference[..frames * FRAME_SAMPLES_PER_CHANNEL],
        );
        write_wav(&out_dir.join("out.wav"), out);
        println!("{label} {bps}");
    };
    let fixed = VoiceBitrate {
        initial_bps: bps,
        min_bps: bps.min(16_000),
        max_bps: bps.max(48_000),
    };
    if let Some(profile) = a[3].strip_prefix("profile-") {
        // A candidate pipeline end to end with no network: VoiceSender (its DSP and encoder at
        // the profile's start bitrate) -> VoiceReceiver, every frame delivered at once.
        let (config, bitrate, tuned) = match profile {
            "app" => (
                VoiceProcessingConfig::default(),
                VoiceBitrate::default(),
                false,
            ),
            "chrome" | "chrome-noagc" => (
                VoiceProcessingConfig {
                    echo_cancellation: true,
                    noise_suppression: Some(hub_audio::NoiseSuppressionLevel::High),
                    ai_noise_suppression: false,
                    automatic_gain_control: profile == "chrome",
                    high_pass_filter: true,
                },
                VoiceBitrate {
                    initial_bps: 40_000,
                    min_bps: 32_000,
                    max_bps: 48_000,
                },
                true,
            ),
            "signal" => (
                VoiceProcessingConfig {
                    echo_cancellation: true,
                    noise_suppression: Some(hub_audio::NoiseSuppressionLevel::Moderate),
                    ai_noise_suppression: false,
                    automatic_gain_control: true,
                    high_pass_filter: true,
                },
                VoiceBitrate {
                    initial_bps: 32_000,
                    min_bps: 32_000,
                    max_bps: 32_000,
                },
                true,
            ),
            other => panic!("unknown profile {other}"),
        };
        let mut sender = VoiceSender::new(config, bitrate).unwrap();
        if tuned {
            sender
                .set_tuning(hub_audio::VoiceTuning {
                    ai_noise_suppression: false,
                    gate_sensitivity: 0,
                })
                .unwrap();
        }
        sender.add_link(VoiceLinkId::new(1), 1).unwrap();
        let mut receiver = VoiceReceiver::new(binding).unwrap();
        let mut out = Vec::new();
        let mut gate_closed = 0usize;
        for i in 0..frames + 20 {
            let ts = 1_000_000 + i as u64 * 20_000;
            if i < frames {
                if let Some(frame) = sender.encode(frame_at(i), ts, false).unwrap() {
                    for r in &frame.recipients {
                        receiver.ingest(&frame.datagram(*r, binding), ts).unwrap();
                    }
                }
                gate_closed += usize::from(!sender.last_capture().open);
            }
            match receiver.playout().unwrap() {
                DecodedPlayout::Waiting => {
                    out.extend(std::iter::repeat_n(0, FRAME_SAMPLES_PER_CHANNEL))
                }
                DecodedPlayout::Frame { pcm, .. } => out.extend(pcm),
            }
        }
        println!(
            "profile {profile}: gate closed {gate_closed}/{frames}, encoder {:?}",
            sender.encoder_settings()
        );
        return save(&out, profile);
    }
    if a[3] == "apm-impulse" {
        // An impulse at block 5's first sample through Sonora (HPF only, 48 kHz); prints where
        // the output's energy lands and the first samples around its peak.
        let config = VoiceProcessingConfig {
            high_pass_filter: true,
            ..off
        };
        let mut p =
            hub_audio::VoiceProcessor::new(config, 48_000, hub_audio::AudioChannels::Mono).unwrap();
        let mut all = Vec::new();
        for k in 0..20usize {
            let mut f = vec![0f32; 480];
            if k == 5 {
                f[0] = 0.5;
            }
            p.process_capture_10ms(&mut f).unwrap();
            all.extend(f);
        }
        let (at, peak) =
            all.iter().enumerate().fold(
                (0, 0f32),
                |m, (i, x)| if x.abs() > m.1.abs() { (i, *x) } else { m },
            );
        println!(
            "impulse in at sample {}, output peak {peak:.4} at sample {at} (delay {} samples = {:.2} ms)",
            5 * 480,
            at as i64 - 2400,
            (at as f64 - 2400.0) / 48.0
        );
        let nz: Vec<usize> = all
            .iter()
            .enumerate()
            .filter(|(_, x)| x.abs() > 1e-4)
            .map(|(i, _)| i)
            .collect();
        println!(
            "first non-zero output sample {:?}, last {:?}",
            nz.first(),
            nz.last()
        );
        println!(
            "around peak: {:?}",
            &all[at.saturating_sub(4)..(at + 6).min(all.len())]
        );
        return;
    }
    if a[3] == "apm-probe" {
        // 1 kHz sine, each 10 ms block at its own amplitude (block k: 0.02 * (1 + k % 9)), through
        // Sonora with only the high-pass filter at 48 kHz. Prints each output block's amplitude
        // as the input block it matches, so a repeated, skipped or shifted block shows at once.
        let config = VoiceProcessingConfig {
            high_pass_filter: true,
            ..off
        };
        let mut p =
            hub_audio::VoiceProcessor::new(config, 48_000, hub_audio::AudioChannels::Mono).unwrap();
        let amp = |k: usize| 0.02 * (1 + k % 9) as f32;
        let mut line = String::new();
        for k in 0..60usize {
            let mut f: Vec<f32> = (0..480)
                .map(|n| {
                    amp(k)
                        * (2.0 * std::f32::consts::PI * 1000.0 * (k * 480 + n) as f32 / 48_000.0)
                            .sin()
                })
                .collect();
            p.process_capture_10ms(&mut f).unwrap();
            let peak_first = f[..240].iter().fold(0f32, |m, x| m.max(x.abs()));
            let peak_last = f[240..].iter().fold(0f32, |m, x| m.max(x.abs()));
            let as_block = |peak: f32| ((peak / 0.02).round() as i64 - 1).rem_euclid(9);
            line.push_str(&format!(
                "in{} out{}/{} ",
                k % 9,
                as_block(peak_first),
                as_block(peak_last)
            ));
            if k % 6 == 5 {
                println!("{line}");
                line.clear();
            }
        }
        return;
    }
    if let Some(rate) = a[3].strip_prefix("apm-") {
        // Sonora with only the high-pass filter, at the input file's own rate (`apm-16000`).
        let rate: u32 = rate.parse().unwrap();
        let config = VoiceProcessingConfig {
            high_pass_filter: true,
            ..off
        };
        let mut p =
            hub_audio::VoiceProcessor::new(config, rate, hub_audio::AudioChannels::Mono).unwrap();
        let block = (rate / 100) as usize;
        let mut out = Vec::new();
        for chunk in reference.chunks_exact(block) {
            let mut f: Vec<f32> = chunk
                .iter()
                .map(|&s| hub_audio::pcm16_to_float(s))
                .collect();
            if std::env::var("LAB_RENDER").is_ok() {
                p.process_render_10ms(&vec![0f32; block]).unwrap();
            }
            p.process_capture_10ms(&mut f).unwrap();
            out.extend(
                f.iter()
                    .map(|&x| (x * 32768.0).round().clamp(-32768.0, 32767.0) as i16),
            );
        }
        let n = out.len();
        let mut wav = Vec::new();
        for part in [
            &b"RIFF"[..],
            &(36 + 2 * n as u32).to_le_bytes(),
            b"WAVEfmt ",
            &16u32.to_le_bytes(),
            &1u16.to_le_bytes(),
            &1u16.to_le_bytes(),
            &rate.to_le_bytes(),
            &(rate * 2).to_le_bytes(),
            &2u16.to_le_bytes(),
            &16u16.to_le_bytes(),
            b"data",
            &(2 * n as u32).to_le_bytes(),
        ] {
            wav.extend_from_slice(part);
        }
        for s in &out {
            wav.extend_from_slice(&s.to_le_bytes());
        }
        fs::write(out_dir.join("out.wav"), wav).unwrap();
        println!("apm hpf at {rate}");
        return;
    }
    if let Some(variant) = a[3].strip_prefix("chain-") {
        // The capture chain alone, no codec: `off`, `off-nohpf`, `default`.
        let config = match variant {
            "off" => off,
            "off-nohpf" => VoiceProcessingConfig {
                high_pass_filter: false,
                ..off
            },
            "ai" => VoiceProcessingConfig {
                ai_noise_suppression: true,
                ..off
            },
            "aec" => VoiceProcessingConfig {
                echo_cancellation: true,
                ..off
            },
            "ns" => VoiceProcessingConfig {
                noise_suppression: Some(hub_audio::NoiseSuppressionLevel::Moderate),
                ..off
            },
            "ns-low" => VoiceProcessingConfig {
                noise_suppression: Some(hub_audio::NoiseSuppressionLevel::Low),
                ..off
            },
            "agc" => VoiceProcessingConfig {
                automatic_gain_control: true,
                ..off
            },
            "noai" => VoiceProcessingConfig {
                ai_noise_suppression: false,
                ..VoiceProcessingConfig::default()
            },
            _ => VoiceProcessingConfig::default(),
        };
        let mut chain = hub_audio::CaptureChain::new(config).unwrap();
        let mut out = Vec::new();
        let mut open = 0;
        for i in 0..frames {
            let p = chain.process(frame_at(i), false).unwrap();
            open += usize::from(p.open);
            out.extend_from_slice(&p.pcm);
        }
        println!("gate open {open}/{frames}");
        return save(&out, &a[3]);
    }
    if a[3] == "sender" || a[3] == "sender-tuned" {
        // VoiceSender (chain off, gate as the app sets it), each packet decoded directly; a
        // frame left to DTX plays as silence. `sender-tuned` applies the app's default tuning.
        let mut s = VoiceSender::new(off, fixed).unwrap();
        if a[3] == "sender-tuned" {
            s.set_tuning(hub_audio::VoiceTuning {
                ai_noise_suppression: false,
                gate_sensitivity: 0,
            })
            .unwrap();
        }
        s.add_link(VoiceLinkId::new(1), 1).unwrap();
        let mut dec = OpusDecoder::new();
        let mut out = Vec::new();
        for i in 0..frames {
            match s
                .encode(frame_at(i), 1_000_000 + i as u64 * 20_000, false)
                .unwrap()
            {
                Some(f) => out.extend(dec.decode(&f.payload).unwrap()),
                None => out.extend(std::iter::repeat_n(0, FRAME_SAMPLES_PER_CHANNEL)),
            }
        }
        println!("tuning {:?}", s.tuning());
        return save(&out, a[3].as_str());
    }
    if a[3] == "receiver" {
        // Raw Opus (DTX on), every non-DTX packet through VoiceReceiver's playout.
        let mut enc = hub_audio::LiveEncoder::new(hub_audio::EncoderSettings {
            bitrate_bps: bps,
            fec: false,
            packet_loss_percent: 0,
        })
        .unwrap();
        let mut r = VoiceReceiver::new(binding).unwrap();
        let mut out = Vec::new();
        let mut seq = 0u64;
        let mut paused = false;
        for i in 0..frames + 20 {
            let ts = 1_000_000 + i as u64 * 20_000;
            if i < frames {
                seq += 1;
                let p = enc.encode(frame_at(i)).unwrap();
                if p.len() > 2 {
                    let flags = if paused {
                        hub_audio::FLAG_DISCONTINUOUS
                    } else {
                        0
                    };
                    paused = false;
                    r.ingest(
                        &hub_audio::MediaDatagram {
                            binding,
                            flags,
                            sequence: seq,
                            capture_timestamp_us: ts,
                            payload: p,
                        },
                        ts,
                    )
                    .unwrap();
                } else {
                    paused = true;
                }
            }
            match r.playout().unwrap() {
                DecodedPlayout::Waiting => {
                    out.extend(std::iter::repeat_n(0, FRAME_SAMPLES_PER_CHANNEL))
                }
                DecodedPlayout::Frame { pcm, .. } => out.extend(pcm),
            }
        }
        return save(&out, "receiver");
    }
    if a[3] == "raw" {
        // Opus alone: the app's encoder settings, every packet decoded, no chain, no playout.
        let mut enc = hub_audio::LiveEncoder::new(hub_audio::EncoderSettings {
            bitrate_bps: bps,
            fec: false,
            packet_loss_percent: 0,
        })
        .unwrap();
        let mut dec = OpusDecoder::new();
        let frames = reference.len() / FRAME_SAMPLES_PER_CHANNEL;
        let mut out = Vec::new();
        for i in 0..frames {
            let packet = enc
                .encode(
                    &reference[i * FRAME_SAMPLES_PER_CHANNEL..(i + 1) * FRAME_SAMPLES_PER_CHANNEL],
                )
                .unwrap();
            out.extend(dec.decode(&packet).unwrap());
        }
        write_wav(
            &out_dir.join("ref.wav"),
            &reference[..frames * FRAME_SAMPLES_PER_CHANNEL],
        );
        write_wav(&out_dir.join("out.wav"), &out);
        println!("raw opus {bps}");
        return;
    }
    let processing = if dsp {
        VoiceProcessingConfig::default()
    } else {
        VoiceProcessingConfig {
            echo_cancellation: false,
            noise_suppression: None,
            ai_noise_suppression: false,
            automatic_gain_control: false,
            ..VoiceProcessingConfig::default()
        }
    };
    let bitrate = VoiceBitrate {
        initial_bps: bps,
        min_bps: bps.min(16_000),
        max_bps: bps.max(48_000),
    };
    let binding = MediaBinding {
        session_id: [7; 16],
        transport_epoch: 1,
    };
    let mut sender = VoiceSender::new(processing, bitrate).unwrap();
    sender.add_link(VoiceLinkId::new(1), 1).unwrap();
    let mut receiver = VoiceReceiver::new(binding).unwrap();
    let frames = reference.len() / FRAME_SAMPLES_PER_CHANNEL;
    let mut out = Vec::new();
    for i in 0..frames + 20 {
        let ts = 1_000_000 + i as u64 * 20_000;
        if i < frames {
            let pcm =
                &reference[i * FRAME_SAMPLES_PER_CHANNEL..(i + 1) * FRAME_SAMPLES_PER_CHANNEL];
            if let Some(frame) = sender.encode(pcm, ts, false).unwrap() {
                for r in &frame.recipients {
                    receiver.ingest(&frame.datagram(*r, binding), ts).unwrap();
                }
            }
        }
        match receiver.playout().unwrap() {
            DecodedPlayout::Waiting => {
                out.extend(std::iter::repeat_n(0, FRAME_SAMPLES_PER_CHANNEL))
            }
            DecodedPlayout::Frame { pcm, .. } => out.extend(pcm),
        }
    }
    write_wav(
        &out_dir.join("ref.wav"),
        &reference[..frames * FRAME_SAMPLES_PER_CHANNEL],
    );
    write_wav(&out_dir.join("out.wav"), &out);
    println!("frames {frames}, encoder {:?}", sender.encoder_settings());
}
