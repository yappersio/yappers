//! Audio lab: the real voice engine over a real internet path with a scripted impairment.
//!
//! One process plays both ends of a call. The sending half (`VoiceSender`: capture chain,
//! Opus, adaptation) encodes a reference recording in real time, 20 ms per frame. Every frame
//! goes as a UDP datagram to a reflector (`_targets/audio-lab/reflector.py`, run on a VPS),
//! which adds the scenario's delay, jitter, spikes, loss and rate cap and sends it back. The
//! receiving half (`VoiceReceiver`: NetEq's adaptive jitter buffer, Opus decode with FEC and
//! RED, time stretching and concealment, then the receive AGC) plays one tick every 20 ms as
//! the app does. Receiver reports travel back through the reflector too, so the
//! sender's adaptation sees the same path, with the round-trip time measured by pings.
//!
//! Writes `out.wav` (what the listener heard, 48 kHz mono), `ticks.csv` (one row per playout
//! tick), `reports.csv` (one row per receiver report with the encoder settings after it) and
//! `summary.json`. `analyse.py` aligns `out.wav` with the reference and scores it.
//!
//! Usage: `audio_lab --ref <48k mono pcm16 wav> --out <dir> --reflector <ip:port>
//!         [--scenario <json>] [--seconds <n>] [--dsp on|off] [--catch-up burst|skip]
//!         [--profile app|direct|chrome|chrome-noagc|signal] [--max-delay-ms <n>]`
//!
//! `--max-delay-ms` caps NetEq's delay in place of the voice profile's
//! (`PlayoutProfile::VOICE.max_delay_ms`), for sweeping it.

use std::{
    collections::VecDeque,
    fs,
    io::Write,
    net::UdpSocket,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use hub_audio::{
    DecodedPlayout, FRAME_SAMPLES_PER_CHANNEL, MediaBinding, PlayoutSource, ReceiverReport,
    VoiceBitrate, VoiceLinkId, VoiceProcessingConfig, VoiceReceiver, VoiceSender,
    decode_media_datagram, encode_media_datagram,
};

const FRAME: Duration = Duration::from_millis(20);
const REPORT_EVERY: u32 = 25; // ticks, 500 ms
const PING_EVERY: u32 = 10; // ticks, 200 ms
const KIND_MEDIA: u8 = b'M';
const KIND_REPORT: u8 = b'R';
const KIND_PING: u8 = b'P';

struct Args {
    reference: PathBuf,
    out: PathBuf,
    reflector: String,
    scenario: String,
    seconds: Option<f64>,
    dsp: bool,
    burst: bool,
    profile: String,
    max_delay_ms: Option<u16>,
}

fn parse_args() -> Args {
    let mut args = std::env::args().skip(1);
    let mut parsed = Args {
        reference: PathBuf::new(),
        out: PathBuf::new(),
        reflector: String::new(),
        scenario: "{}".into(),
        seconds: None,
        dsp: true,
        burst: false,
        profile: String::new(),
        max_delay_ms: None,
    };
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .unwrap_or_else(|| panic!("{flag} needs a value"));
        match flag.as_str() {
            "--ref" => parsed.reference = value.into(),
            "--out" => parsed.out = value.into(),
            "--reflector" => parsed.reflector = value,
            "--scenario" => parsed.scenario = value,
            "--seconds" => parsed.seconds = Some(value.parse().expect("seconds")),
            "--dsp" => parsed.dsp = value == "on",
            "--catch-up" => parsed.burst = value == "burst",
            "--profile" => parsed.profile = value,
            "--max-delay-ms" => parsed.max_delay_ms = Some(value.parse().expect("max delay")),
            other => panic!("unknown flag {other}"),
        }
    }
    assert!(!parsed.reflector.is_empty(), "--reflector is required");
    parsed
}

/// A 48 kHz mono 16-bit PCM WAV, read with no dependency: the `fmt ` and `data` chunks.
fn read_wav(path: &Path) -> Vec<i16> {
    let bytes = fs::read(path).expect("read reference wav");
    assert_eq!(&bytes[0..4], b"RIFF", "not a RIFF file");
    let mut at = 12;
    let mut format = None;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let len = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
        let body = &bytes[at + 8..(at + 8 + len).min(bytes.len())];
        if id == b"fmt " {
            let channels = u16::from_le_bytes([body[2], body[3]]);
            let rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
            let bits = u16::from_le_bytes([body[14], body[15]]);
            format = Some((channels, rate, bits));
        } else if id == b"data" {
            let (channels, rate, bits) = format.expect("fmt before data");
            assert!(
                channels == 1 && rate == 48_000 && bits == 16,
                "need 48 kHz mono pcm16, got {channels} ch {rate} Hz {bits} bit"
            );
            return body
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

/// Sleeps until `deadline` within about 0.1 ms: a coarse OS sleep, then a spin, since a
/// Windows sleep can overshoot by a whole scheduler quantum.
fn sleep_until(deadline: Instant) {
    loop {
        let now = Instant::now();
        if now >= deadline {
            return;
        }
        let left = deadline - now;
        if left > Duration::from_millis(3) {
            thread::sleep(left - Duration::from_millis(2));
        } else {
            std::hint::spin_loop();
        }
    }
}

fn report_bytes(report: &ReceiverReport) -> Vec<u8> {
    let mut b = vec![KIND_REPORT];
    b.extend_from_slice(&report.transport_epoch.to_le_bytes());
    b.extend_from_slice(&report.highest_sequence.to_le_bytes());
    for v in [
        report.received_frames,
        report.lost_frames,
        report.late_frames,
        report.jitter_ms,
    ] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.push(report.queue_frames);
    for v in [
        report.send_pressure_drops,
        report.rtt_ms,
        report.interval_ms,
    ] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b
}

fn parse_report(b: &[u8]) -> ReceiverReport {
    let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    ReceiverReport {
        transport_epoch: u32::from_le_bytes(b[1..5].try_into().unwrap()),
        highest_sequence: u64::from_le_bytes(b[5..13].try_into().unwrap()),
        received_frames: u16_at(13),
        lost_frames: u16_at(15),
        late_frames: u16_at(17),
        jitter_ms: u16_at(19),
        queue_frames: b[21],
        send_pressure_drops: u16_at(22),
        rtt_ms: u16_at(24),
        interval_ms: u16_at(26),
    }
}

#[derive(Default)]
struct Shared {
    /// Media frames received, with their arrival in microseconds since the start.
    media: VecDeque<(Vec<u8>, u64)>,
    /// Receiver reports that came back through the reflector.
    reports: VecDeque<ReceiverReport>,
    /// Smoothed round-trip time of the pings, in ms.
    rtt_ms: f64,
    pings: Vec<(u64, f64)>,
}

fn source_name(source: PlayoutSource) -> &'static str {
    match source {
        PlayoutSource::Packet => "packet",
        PlayoutSource::Accelerated => "accelerate",
        PlayoutSource::Decelerated => "decelerate",
        PlayoutSource::ComfortNoise => "cng",
        PlayoutSource::Merge => "merge",
        PlayoutSource::Concealed => "expand",
    }
}

fn main() {
    let args = parse_args();
    fs::create_dir_all(&args.out).expect("out dir");
    let mut reference = read_wav(&args.reference);
    if let Some(seconds) = args.seconds {
        reference.truncate((seconds * 48_000.0) as usize);
    }
    let frames = reference.len() / FRAME_SAMPLES_PER_CHANNEL;
    reference.truncate(frames * FRAME_SAMPLES_PER_CHANNEL);
    write_wav(&args.out.join("ref.wav"), &reference);

    let socket = UdpSocket::bind("0.0.0.0:0").expect("bind");
    socket.connect(&args.reflector).expect("connect reflector");
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    socket
        .send(format!("CFG {}", args.scenario).as_bytes())
        .unwrap();
    let mut buf = [0u8; 4096];
    let n = socket.recv(&mut buf).expect("reflector did not answer CFG");
    assert!(
        buf[..n].starts_with(b"OK "),
        "reflector refused the scenario"
    );
    let applied = String::from_utf8_lossy(&buf[3..n]).to_string();
    socket
        .set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();

    let binding = MediaBinding {
        session_id: [7; 16],
        transport_epoch: 1,
    };
    let link = VoiceLinkId::new(1);
    let processing = if args.dsp {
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
    // Candidate pipelines from docs/audio/reference-pipelines-2026-12-02.md.
    let (processing, bitrate) = match args.profile.as_str() {
        "" | "app" => (processing, VoiceBitrate::default()),
        // A direct (1:1) call as the app runs it: 48-64 kbit/s with RED.
        "direct" => (
            processing,
            VoiceBitrate {
                initial_bps: hub_audio::DIRECT_INITIAL_BITRATE_BPS,
                min_bps: hub_audio::DIRECT_MIN_BITRATE_BPS,
                max_bps: hub_audio::DIRECT_MAX_BITRATE_BPS,
            },
        ),
        "chrome" | "chrome-noagc" => (
            VoiceProcessingConfig {
                echo_cancellation: true,
                noise_suppression: Some(hub_audio::NoiseSuppressionLevel::High),
                ai_noise_suppression: false,
                automatic_gain_control: args.profile == "chrome",
                high_pass_filter: true,
            },
            VoiceBitrate {
                initial_bps: 40_000,
                min_bps: 32_000,
                max_bps: 48_000,
            },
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
        ),
        other => panic!("unknown profile {other}"),
    };
    let mut sender = VoiceSender::new(processing, bitrate).expect("sender");
    sender
        .set_redundancy(args.profile == "direct")
        .expect("redundancy");
    if !matches!(args.profile.as_str(), "" | "app" | "direct") {
        // No RNNoise, so the gate has no voice probability and stays open (sensitivity 0).
        sender
            .set_tuning(hub_audio::VoiceTuning {
                ai_noise_suppression: false,
                gate_sensitivity: 0,
            })
            .expect("tuning");
    }
    sender
        .add_link(link, binding.transport_epoch)
        .expect("link");
    let playout = hub_audio::PlayoutProfile {
        max_delay_ms: args
            .max_delay_ms
            .unwrap_or(hub_audio::PlayoutProfile::VOICE.max_delay_ms),
        ..hub_audio::PlayoutProfile::VOICE
    };
    let mut receiver = VoiceReceiver::with_profile(binding, playout).expect("receiver");

    let start = Instant::now();
    let micros = move || start.elapsed().as_micros() as u64;
    let shared = Arc::new(Mutex::new(Shared::default()));
    let done = Arc::new(AtomicBool::new(false));

    // Receive thread: timestamps every datagram as it lands.
    let rx = {
        let socket = socket.try_clone().unwrap();
        let shared = Arc::clone(&shared);
        let done = Arc::clone(&done);
        thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while !done.load(Ordering::Relaxed) {
                let Ok(n) = socket.recv(&mut buf) else {
                    continue;
                };
                let now = micros();
                let data = &buf[..n];
                let mut s = shared.lock().unwrap();
                match data.first() {
                    Some(&KIND_MEDIA) => s.media.push_back((data[1..].to_vec(), now)),
                    Some(&KIND_REPORT) => {
                        let report = parse_report(data);
                        s.reports.push_back(report);
                    }
                    Some(&KIND_PING) => {
                        let sent = u64::from_le_bytes(data[1..9].try_into().unwrap());
                        let rtt = (now - sent) as f64 / 1000.0;
                        s.rtt_ms = if s.rtt_ms == 0.0 {
                            rtt
                        } else {
                            s.rtt_ms * 0.8 + rtt * 0.2
                        };
                        s.pings.push((now, rtt));
                    }
                    _ => {}
                }
            }
        })
    };

    // Send thread: the capture clock, one frame per 20 ms, plus pings and the reports'
    // return leg (reports go out from the playout loop below).
    let tx = {
        let socket = socket.try_clone().unwrap();
        let shared = Arc::clone(&shared);
        let reference = reference.clone();
        thread::spawn(move || {
            let mut sent_frames = 0u64;
            let mut settings_log = Vec::new();
            for i in 0..frames {
                sleep_until(start + FRAME * (i as u32 + 1));
                let pcm =
                    &reference[i * FRAME_SAMPLES_PER_CHANNEL..(i + 1) * FRAME_SAMPLES_PER_CHANNEL];
                let capture_us = micros().max(1);
                if let Some(frame) = sender.encode(pcm, capture_us, false).expect("encode") {
                    for recipient in &frame.recipients {
                        let datagram = frame.datagram(*recipient, binding);
                        let mut bytes = vec![KIND_MEDIA];
                        bytes.extend(encode_media_datagram(&datagram).expect("datagram"));
                        let _ = socket.send(&bytes);
                        sent_frames += 1;
                    }
                }
                if (i as u32).is_multiple_of(PING_EVERY) {
                    let mut ping = vec![KIND_PING];
                    ping.extend_from_slice(&micros().to_le_bytes());
                    let _ = socket.send(&ping);
                }
                let reports: Vec<_> = shared.lock().unwrap().reports.drain(..).collect();
                for report in reports {
                    let outcome = sender.apply_receiver_report(link, report);
                    let s = sender.encoder_settings();
                    settings_log.push(
                        format!(
                            "{},{},{},{},{},{},{},{},{},{}",
                            micros() / 1000,
                            report.received_frames,
                            report.lost_frames,
                            report.late_frames,
                            report.jitter_ms,
                            report.queue_frames,
                            report.rtt_ms,
                            s.bitrate_bps,
                            s.fec,
                            s.packet_loss_percent
                        ) + if outcome.is_err() { ",rejected" } else { ",ok" },
                    );
                }
            }
            (sent_frames, settings_log)
        })
    };

    // Playout loop: the app's 20 ms tick; missed ticks are skipped as the app skips them
    // (`--catch-up burst` replays them, as the app did before the 2026-12 voice engine work).
    let mut out: Vec<i16> = Vec::with_capacity(reference.len() + 48_000 * 3);
    let mut ticks = String::from("tick,ms,source,target_delay_ms,current_delay_ms\n");
    let mut counts = std::collections::BTreeMap::<&str, u64>::new();
    let mut overflow = 0u64;
    let total_ticks = frames as u32 + 150; // 3 s of tail for the delay to drain
    let mut tick = 0u32;
    while tick < total_ticks {
        let due = start + FRAME * (tick + 1);
        sleep_until(due);
        let behind = (Instant::now() - due).as_micros() as u32 / 20_000;
        if behind > 0 && !args.burst {
            tick += behind; // Skip: missed ticks are dropped, the output gets silence.
            out.extend(std::iter::repeat_n(
                0,
                behind as usize * FRAME_SAMPLES_PER_CHANNEL,
            ));
        }
        let arrived: Vec<_> = shared.lock().unwrap().media.drain(..).collect();
        for (bytes, arrival) in arrived {
            let frame = decode_media_datagram(&bytes, binding).expect("decode datagram");
            if let Ok(hub_audio::PlayoutPush::Duplicate) = receiver.ingest(&frame, arrival) {
                overflow += 1;
            }
        }
        let name = match receiver.playout().expect("playout") {
            DecodedPlayout::Waiting => {
                out.extend(std::iter::repeat_n(0, FRAME_SAMPLES_PER_CHANNEL));
                "waiting"
            }
            DecodedPlayout::Frame { pcm, source } => {
                out.extend_from_slice(pcm);
                source_name(source)
            }
        };
        *counts.entry(name).or_default() += 1;
        let stats = receiver.stats();
        ticks.push_str(&format!(
            "{tick},{},{name},{},{}
",
            micros() / 1000,
            stats.target_delay_ms,
            stats.current_delay_ms
        ));
        if (tick + 1).is_multiple_of(REPORT_EVERY)
            && let Some(mut report) = receiver.take_receiver_report()
        {
            let rtt = shared.lock().unwrap().rtt_ms;
            // The report's leg goes through the same reflector, and the sender sees the
            // call's round trip: there and back, twice the lab loop.
            report.rtt_ms = (rtt * 2.0).round().min(f64::from(u16::MAX)) as u16;
            let report = ReceiverReport {
                rtt_ms: report.rtt_ms.min(hub_audio::RECEIVER_REPORT_MAX_RTT_MS),
                ..report
            };
            let _ = socket.send(&report_bytes(&report));
        }
        tick += 1;
    }
    done.store(true, Ordering::Relaxed);
    let (sent_frames, settings_log) = tx.join().unwrap();
    rx.join().unwrap();

    write_wav(&args.out.join("out.wav"), &out);
    fs::write(args.out.join("ticks.csv"), ticks).unwrap();
    let mut reports = String::from(
        "ms,received,lost,late,jitter_ms,queue,rtt_ms,bitrate_bps,fec,loss_hint,applied\n",
    );
    for line in &settings_log {
        reports.push_str(line);
        reports.push('\n');
    }
    fs::write(args.out.join("reports.csv"), reports).unwrap();
    let pings = shared.lock().unwrap().pings.clone();
    let mut rtts: Vec<f64> = pings.iter().map(|p| p.1).collect();
    rtts.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pct = |q: f64| {
        rtts.get(((rtts.len() as f64 - 1.0) * q) as usize)
            .copied()
            .unwrap_or(f64::NAN)
    };
    socket.send(b"STATS").ok();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut reflector_stats = String::from("null");
    for _ in 0..20 {
        if let Ok(n) = socket.recv(&mut buf)
            && buf[..n].starts_with(b"ST ")
        {
            reflector_stats = String::from_utf8_lossy(&buf[3..n]).to_string();
            break;
        }
    }
    let neteq = receiver.stats();
    let late = neteq.late_packets;
    let counts_json = counts
        .iter()
        .map(|(k, v)| format!("\"{k}\":{v}"))
        .collect::<Vec<_>>()
        .join(",");
    let summary = format!(
        "{{\"scenario\":{applied},\"frames\":{frames},\"sent_frames\":{sent_frames},\"ticks\":{{{counts_json}}},\
         \"late_pushes\":{late},\"overflow_pushes\":{overflow},\"neteq\":{{\"concealed_samples\":{},\"silent_concealed_samples\":{},\"fec_packets\":{},\"max_target_ms\":{}}},\"ping_rtt_ms\":{{\"p50\":{:.1},\"p95\":{:.1},\"max\":{:.1}}},\
         \"dsp\":{},\"profile\":\"{}\",\"catch_up\":\"{}\",\"max_delay_ms\":{},\"reflector\":{reflector_stats}}}",
        neteq.concealed_samples,
        neteq.silent_concealed_samples,
        neteq.fec_packets_received,
        neteq.max_target_delay_ms,
        pct(0.5),
        pct(0.95),
        pct(1.0),
        args.dsp,
        args.profile,
        if args.burst { "burst" } else { "skip" },
        playout.max_delay_ms
    );
    let mut f = fs::File::create(args.out.join("summary.json")).unwrap();
    f.write_all(summary.as_bytes()).unwrap();
    println!("{summary}");
}
