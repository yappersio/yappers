//! What a voice session does with the media settings: a person's volume
//! reaches the links their account holds, the moment a link comes up and
//! whenever the volume changes. The links here are engine links with no
//! transport, wired to their accounts the way `SessionCore::insert_link` does.

use hub_audio::{FRAME_SAMPLES_PER_CHANNEL, PeerVolume, VoiceSender};
use tokio_util::sync::CancellationToken;

use super::*;

const EPOCH: u32 = 7;
const START_US: u64 = 1_000_000;
const FRAME_US: u64 = 20_000;

fn binding(marker: u8) -> MediaBinding {
    MediaBinding {
        session_id: [marker; 16],
        transport_epoch: EPOCH,
    }
}

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn muted() -> PeerVolume {
    PeerVolume {
        gain_percent: 100,
        muted: true,
    }
}

/// A steady tone on a multiple of 50 Hz, a whole number of cycles in a frame.
fn tone(frequency_hz: u32) -> Vec<i16> {
    (0..FRAME_SAMPLES_PER_CHANNEL)
        .map(|sample| {
            let phase = std::f32::consts::TAU * frequency_hz as f32 * sample as f32 / 48_000.0;
            (phase.sin() * 8_000.0) as i16
        })
        .collect()
}

fn tone_amplitude(pcm: &[i16], frequency_hz: u32) -> f64 {
    let (mut real, mut imaginary) = (0.0_f64, 0.0_f64);
    for (index, sample) in pcm.iter().enumerate() {
        let phase = std::f64::consts::TAU * f64::from(frequency_hz) * index as f64 / 48_000.0;
        real += f64::from(*sample) * phase.cos();
        imaginary -= f64::from(*sample) * phase.sin();
    }
    2.0 * real.hypot(imaginary) / pcm.len() as f64
}

/// The sender at the far end of one link, speaking a steady tone.
struct Remote {
    sender: VoiceSender,
    binding: MediaBinding,
    marker: u8,
    speech: Vec<i16>,
}

impl Remote {
    fn new(marker: u8) -> Self {
        let plain = VoiceProcessingConfig {
            echo_cancellation: false,
            noise_suppression: None,
            ai_noise_suppression: false,
            automatic_gain_control: false,
            high_pass_filter: false,
        };
        let mut sender = VoiceSender::new(plain, VoiceBitrate::default()).unwrap();
        sender.add_link(VoiceLinkId::new(0), EPOCH).unwrap();
        Self {
            sender,
            binding: binding(marker),
            marker,
            speech: tone(u32::from(marker) * 50 + 300),
        }
    }

    fn frequency_hz(&self) -> u32 {
        u32::from(self.marker) * 50 + 300
    }

    fn frame(&mut self, tick: u64) -> MediaDatagram {
        let frame = self
            .sender
            .encode(&self.speech, START_US + tick * FRAME_US, false)
            .unwrap()
            .expect("a tone is never left to DTX");
        frame.datagram(frame.recipients[0], self.binding)
    }
}

/// A session core over `settings` with no link yet.
fn core(settings: VoiceMediaSettings) -> SessionCore {
    let plain = VoiceProcessingConfig {
        echo_cancellation: false,
        noise_suppression: None,
        ai_noise_suppression: false,
        automatic_gain_control: false,
        high_pass_filter: false,
    };
    let (event_sender, _events) = mpsc::channel(1);
    SessionCore {
        engine: VoiceEngine::new(plain, VoiceBitrate::default()).unwrap(),
        bitrate: VoiceBitrate::default(),
        local_device: DeviceId::from_bytes([1; 32]),
        activity: Arc::new(VoiceActivity::default()),
        receive: Arc::new(Mutex::new(super::super::VoiceReceiveTotals::default())),
        settings,
        links: BTreeMap::new(),
        link_accounts: BTreeMap::new(),
        finished: Vec::new(),
        event_sender,
        next_link: 1,
        forwarding: None,
        started: tokio::time::Instant::now(),
    }
}

/// Brings a link of `account`'s device `link` up in the core the way a
/// session does: in the engine, tied to its account, and at the account
/// volume.
fn link_up(core: &mut SessionCore, link: u64, account_id: AccountId) -> (VoiceLinkId, Remote) {
    let marker = link as u8;
    let link = VoiceLinkId::new(link);
    let speaker = VoiceSpeaker {
        account_id,
        device_id: DeviceId::from_bytes([marker; 32]),
    };
    core.engine
        .add_link(link, VoiceLinkKind::Peer, binding(marker), speaker)
        .unwrap();
    core.link_accounts.insert(link, account_id);
    let volume = core.settings.peer_volume(account_id);
    core.engine.set_account_volume(account_id, volume);
    (link, Remote::new(marker))
}

/// How loud each link tone is in the mix, summed over the frames from
/// `measured_from` of `ticks`, which feed the links their remotes speech.
fn heard(
    core: &mut SessionCore,
    remotes: &mut [(VoiceLinkId, Remote)],
    ticks: std::ops::Range<u64>,
    measured_from: u64,
) -> Vec<f64> {
    let mut amplitudes = vec![0.0; remotes.len()];
    for tick in ticks {
        for (link, remote) in remotes.iter_mut() {
            let frame = remote.frame(tick);
            core.engine
                .ingest(*link, frame, START_US + tick * FRAME_US)
                .unwrap();
        }
        if let Some(mix) = core
            .engine
            .playout(None)
            .unwrap()
            .filter(|_| tick >= measured_from)
        {
            for (amplitude, (_, remote)) in amplitudes.iter_mut().zip(remotes.iter()) {
                *amplitude += tone_amplitude(&mix, remote.frequency_hz());
            }
        }
    }
    amplitudes
}

#[test]
fn a_volume_set_before_a_person_joins_applies_the_moment_their_link_comes_up() {
    let settings = VoiceMediaSettings::new(CancellationToken::new());
    settings.set_peer_volume(account(7), muted());
    let mut core = core(settings);

    let mut remotes = vec![
        link_up(&mut core, 1, account(7)),
        link_up(&mut core, 2, account(8)),
    ];
    let amplitudes = heard(&mut core, &mut remotes, 0..30, 10);
    assert!(
        amplitudes[1] > 10_000.0,
        "everyone else is: {}",
        amplitudes[1]
    );
    // Relative, as the engine's own volume test is: the codec leaves a trace
    // of the other tone in the muted one's band.
    assert!(
        amplitudes[0] < amplitudes[1] / 20.0,
        "the muted person is not heard: {}",
        amplitudes[0]
    );
}

#[test]
fn a_volume_changed_while_linked_reaches_every_link_of_that_person_and_no_other() {
    let settings = VoiceMediaSettings::new(CancellationToken::new());
    let mut core = core(settings.clone());
    // One person on two devices, and another on one.
    let mut remotes = vec![
        link_up(&mut core, 1, account(7)),
        link_up(&mut core, 2, account(7)),
        link_up(&mut core, 3, account(8)),
    ];
    let before = heard(&mut core, &mut remotes, 0..30, 10);
    assert!(before.iter().all(|amplitude| *amplitude > 10_000.0));

    settings.set_peer_volume(
        account(7),
        PeerVolume {
            gain_percent: 50,
            muted: false,
        },
    );
    core.apply_volumes();
    // The frame the change lands in ramps; the second measured is past it.
    let after = heard(&mut core, &mut remotes, 30..60, 40);
    for index in [0, 1] {
        assert!(
            (after[index] / before[index] - 0.5).abs() < 0.1,
            "both devices of the person play at half: {} against {}",
            after[index],
            before[index]
        );
    }
    assert!(
        (after[2] / before[2] - 1.0).abs() < 0.1,
        "the other person is untouched: {} against {}",
        after[2],
        before[2]
    );
}
