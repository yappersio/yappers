//! DM call ring admission (`docs/design/dm-calls.md`): a DIRECT live-audio
//! session admitted before anyone answers it, against the accepted contact
//! and both devices' places in their accounts' current manifests, instead
//! of durable audio controls.
//!
//! The caller builds a ring's parameters from what it holds now: its own
//! current manifest and device, the callee's manifest from its HubCard, a
//! fresh random offer id and admission secret that only satisfy the
//! hello's shape, and the ring time as the accepted time. The callee admits
//! exactly those parameters when it derives the same from what it holds and
//! the ring time is within the allowed clock skew of its own clock.

use std::sync::Arc;

use hub_core::{
    audio::{
        AudioAdmissionSecret, AudioCodecProfile, AudioParticipant, AudioScope, AudioScopeKind,
        AudioSessionContext, derive_audio_admission_capability_id,
    },
    audio_session::{
        AudioSessionHello, AudioSessionParameters, AudioSessionParticipantBinding,
        AudioSessionProof, AudioSessionRole as HandshakeRole, AudioSessionTranscript,
    },
    ids::{AccountId, AudioSessionId, CapabilityId, DeviceId, IrohEndpointId, PacketId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, AUDIO_CHANNELS, AUDIO_FRAME_DURATION_MS, AUDIO_MAX_BITRATE_BPS,
        AUDIO_MAX_DURATION_MS, AUDIO_MIN_BITRATE_BPS, AUDIO_SAMPLE_RATE_HZ,
    },
    manifest::{ActiveDeviceEntry, DeviceManifest},
    wire::WireVersion,
};
use hub_crypto::{
    AudioSessionExporterSecret, DeviceKeyBundle, EntropySource, OsEntropy,
    create_audio_session_proof, verify_audio_session_proof,
};
use hub_net::{
    AuthenticatedTransportPeer,
    live_audio::{AudioHandshakeError, AudioSessionInitiatorAuth},
};

use super::{
    AudioRuntimeError, AuthorityBasis, HubAudioAuthority, HubAudioHandshakeAttempt,
    admission::{
        AdmissionError, current_local_authority, exact_active_device, require_accepted_contact,
    },
    fresh_nonce, fresh_transport_epoch, handshake_admission_error, runtime_time_ms, unix_time_ms,
};
use crate::HubApp;

/// A ring's authority as one side holds it now.
pub(super) struct RingSnapshot {
    local_manifest: DeviceManifest,
    peer_manifest: DeviceManifest,
    local_entry: ActiveDeviceEntry,
    peer_entry: ActiveDeviceEntry,
}

impl RingSnapshot {
    fn authority(
        &self,
        app: Arc<HubApp>,
        local_account_id: AccountId,
        local_device: Arc<DeviceKeyBundle>,
    ) -> HubAudioAuthority {
        HubAudioAuthority {
            app,
            local_account_id,
            local_device,
            peer_account_id: self.peer_manifest.id_body.account_id,
            peer_device: self.peer_entry.clone(),
            basis: AuthorityBasis::Ring,
        }
    }

    const fn local(&self) -> (&DeviceManifest, &ActiveDeviceEntry) {
        (&self.local_manifest, &self.local_entry)
    }

    const fn peer(&self) -> (&DeviceManifest, &ActiveDeviceEntry) {
        (&self.peer_manifest, &self.peer_entry)
    }

    /// The peer device still holds the keys and endpoint `accepted` names.
    pub(super) fn keeps_peer_device(&self, accepted: &ActiveDeviceEntry) -> bool {
        self.peer_entry.signing_public_key == accepted.signing_public_key
            && self.peer_entry.encryption_public_key == accepted.encryption_public_key
            && self.peer_entry.iroh_endpoint_id == accepted.iroh_endpoint_id
    }
}

/// Loads a ring's authority: the peer is an accepted contact, this device is
/// active with its own keys in the local account's current manifest, and the
/// peer device is active in the peer account's current manifest, as its
/// HubCard carries it.
pub(super) fn load_ring_snapshot(
    app: &HubApp,
    local_account_id: AccountId,
    local_device: &DeviceKeyBundle,
    peer_account_id: AccountId,
    peer_device: (DeviceId, u32),
) -> Result<RingSnapshot, AdmissionError> {
    let (local_checkpoint, local_manifest) = current_local_authority(app, local_account_id)?;
    require_accepted_contact(&local_checkpoint, peer_account_id)?;
    let local_entry = exact_active_device(
        &local_manifest,
        participant(
            &local_manifest,
            local_device.device_id(),
            local_device.generation(),
        ),
    )?;
    if local_entry.signing_public_key != local_device.signing_key().public_key()
        || local_entry.encryption_public_key != local_device.encryption_key().public_key()
    {
        return Err(AdmissionError::Changed);
    }
    let peer_authority = app
        .store()
        .peer_destinations()
        .prepare_current_device(
            local_account_id,
            peer_account_id,
            hub_store::DeviceRouteSelector {
                account_id: peer_account_id,
                device_id: peer_device.0,
                device_generation: peer_device.1,
            },
        )
        .map_err(|_| AdmissionError::Changed)?;
    let peer_manifest = peer_authority.manifest().clone();
    if peer_manifest.id_body.account_id != peer_account_id {
        return Err(AdmissionError::Changed);
    }
    let peer_entry = exact_active_device(
        &peer_manifest,
        participant(&peer_manifest, peer_device.0, peer_device.1),
    )?;
    Ok(RingSnapshot {
        local_manifest,
        peer_manifest,
        local_entry,
        peer_entry,
    })
}

/// Why a DM call cannot ring a peer account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RingTargetsError {
    /// The peer is no accepted contact, or the local authority is not current.
    NotAContact,
    /// The store could not be read.
    Unavailable,
}

/// Fresh call-level authority, shared by ringing and connected calls. Only a
/// proved local private-policy block gets a specific block explanation.
pub(crate) fn dm_call_current_authority(
    app: &HubApp,
    local_account_id: AccountId,
    local_device: &DeviceKeyBundle,
    peer_account_id: AccountId,
) -> Result<(), crate::dm_call::DmCallEndReason> {
    use crate::dm_call::DmCallEndReason as Reason;
    let identity = app
        .store()
        .local_identity()
        .map_err(|_| Reason::AuthorityChanged)?
        .ok_or(Reason::AuthorityChanged)?;
    if identity.account_id() != local_account_id
        || identity.device_id() != local_device.device_id()
        || identity.device_generation() != local_device.generation()
    {
        return Err(Reason::AuthorityChanged);
    }
    let (checkpoint, manifest) =
        current_local_authority(app, local_account_id).map_err(|_| Reason::AuthorityChanged)?;
    if checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .any(|contact| {
            contact.peer_account == peer_account_id
                && contact.state == hub_core::wire::ContactState::BLOCKED
                && contact.private_policy_operation_id.is_some()
        })
    {
        return Err(Reason::BlockedLocally);
    }
    require_accepted_contact(&checkpoint, peer_account_id).map_err(|_| Reason::ContactEnded)?;
    let entry = exact_active_device(
        &manifest,
        participant(
            &manifest,
            local_device.device_id(),
            local_device.generation(),
        ),
    )
    .map_err(|_| Reason::AuthorityChanged)?;
    if entry.signing_public_key != local_device.signing_key().public_key()
        || entry.encryption_public_key != local_device.encryption_key().public_key()
    {
        return Err(Reason::AuthorityChanged);
    }
    Ok(())
}

/// The devices a DM call to `peer_account_id` rings: every active device of
/// the peer account's current manifest, while it is an accepted contact.
pub(crate) fn dm_call_ring_targets(
    app: &HubApp,
    local_account_id: AccountId,
    peer_account_id: AccountId,
) -> Result<Vec<ActiveDeviceEntry>, RingTargetsError> {
    let targets_error = |error| match error {
        AdmissionError::Unavailable => RingTargetsError::Unavailable,
        AdmissionError::Changed | AdmissionError::RoomScopeUnsupported => {
            RingTargetsError::NotAContact
        }
    };
    let (local_checkpoint, _) =
        current_local_authority(app, local_account_id).map_err(targets_error)?;
    require_accepted_contact(&local_checkpoint, peer_account_id).map_err(targets_error)?;
    let authority = app
        .store()
        .peer_destinations()
        .prepare_current(local_account_id, peer_account_id, None)
        .map_err(|_| RingTargetsError::Unavailable)?;
    let manifest = authority.manifest();
    if manifest.id_body.account_id != peer_account_id {
        return Err(RingTargetsError::NotAContact);
    }
    Ok(manifest.id_body.active_devices.as_slice().to_vec())
}

/// One ring to one peer device, ready to dial: the initiator hello, this
/// device's endpoint id and the handshake's authorization.
pub(crate) struct PreparedRing {
    pub(crate) hello: AudioSessionHello,
    pub(crate) local_endpoint_id: IrohEndpointId,
    pub(crate) authorization: RingInitiatorAuthService,
}

/// Prepares the ring of call `call_id` to `peer_device`, one active device of
/// `peer_account_id` (see the module doc).
pub(crate) fn prepare_ring(
    app: Arc<HubApp>,
    local_account_id: AccountId,
    local_device: Arc<DeviceKeyBundle>,
    call_id: AudioSessionId,
    peer_account_id: AccountId,
    peer_device: &ActiveDeviceEntry,
) -> Result<PreparedRing, AudioRuntimeError> {
    let now_ms = runtime_time_ms()?;
    let peer_device = (peer_device.device_id, peer_device.device_generation);
    let snapshot = load_ring_snapshot(
        &app,
        local_account_id,
        &local_device,
        peer_account_id,
        peer_device,
    )?;
    let admission_secret = AudioAdmissionSecret::from_bytes(fresh_secret()?);
    let terms = RingTerms {
        call_id,
        offer_packet_id: PacketId::from_bytes(fresh_secret()?),
        admission_capability_id: derive_audio_admission_capability_id(&admission_secret),
        transport_epoch: fresh_transport_epoch(&mut OsEntropy)?,
        accepted_at_ms: now_ms,
    };
    let parameters = ring_parameters(snapshot.local(), snapshot.peer(), terms)
        .ok_or(AudioRuntimeError::ClockUnavailable)?;
    let hello = AudioSessionHello {
        version: WireVersion::new(),
        role: HandshakeRole::INITIATOR,
        parameters,
        connection_nonce: fresh_nonce(&mut OsEntropy)?,
    };
    Ok(PreparedRing {
        hello,
        local_endpoint_id: snapshot.local_entry.iroh_endpoint_id,
        authorization: RingInitiatorAuthService {
            app,
            local_account_id,
            local_device,
            peer_account_id,
            peer_device,
            parameters,
            admission_secret,
        },
    })
}

/// Admits a ring's `parameters` on the callee: they name this device as the
/// answerer and one device of an accepted contact as the offerer, exactly as
/// this device holds both now, and were stamped within the allowed clock
/// skew of its own clock.
pub(super) fn admit_ring(
    app: &HubApp,
    local_account_id: AccountId,
    local_device: &DeviceKeyBundle,
    parameters: AudioSessionParameters,
) -> Result<RingSnapshot, AudioHandshakeError> {
    let offerer = parameters.context.offerer;
    if parameters.context.answerer.account_id != local_account_id {
        return Err(AudioHandshakeError::EndpointOrRoleMismatch);
    }
    if unix_time_ms()?.abs_diff(parameters.accepted_at_ms) > ALLOWED_CLOCK_SKEW_MS {
        return Err(AudioHandshakeError::Rejected(
            "ring time is outside the clock skew",
        ));
    }
    let snapshot = load_ring_snapshot(
        app,
        local_account_id,
        local_device,
        offerer.account_id,
        (offerer.device_id, offerer.device_generation),
    )
    .map_err(handshake_admission_error)?;
    if ring_parameters(snapshot.peer(), snapshot.local(), RingTerms::of(parameters))
        != Some(parameters)
    {
        return Err(AudioHandshakeError::Rejected("audio session mismatch"));
    }
    Ok(snapshot)
}

/// The responder hello and handshake attempt of an admitted ring.
pub(super) fn ring_responder(
    app: Arc<HubApp>,
    local_account_id: AccountId,
    local_device: Arc<DeviceKeyBundle>,
    peer: AuthenticatedTransportPeer,
    initiator: &AudioSessionHello,
) -> Result<(AudioSessionHello, HubAudioHandshakeAttempt), AudioHandshakeError> {
    let snapshot = admit_ring(&app, local_account_id, &local_device, initiator.parameters)?;
    if peer.endpoint_id() != snapshot.peer_entry.iroh_endpoint_id {
        return Err(AudioHandshakeError::EndpointOrRoleMismatch);
    }
    let responder = AudioSessionHello {
        version: WireVersion::new(),
        role: HandshakeRole::RESPONDER,
        parameters: initiator.parameters,
        connection_nonce: fresh_nonce(&mut OsEntropy)
            .map_err(|_| AudioHandshakeError::Rejected("entropy unavailable"))?,
    };
    let authority = snapshot.authority(app, local_account_id, local_device);
    Ok((responder, HubAudioHandshakeAttempt { authority }))
}

/// This device's responder proof of an admitted ring.
pub(super) fn prove_ring_responder(
    app: &HubApp,
    local_account_id: AccountId,
    local_device: &DeviceKeyBundle,
    transcript: &AudioSessionTranscript,
    exporter: &AudioSessionExporterSecret,
) -> Result<AudioSessionProof, AudioHandshakeError> {
    let parameters = transcript.hello_transcript.initiator_hello.parameters;
    let snapshot = admit_ring(app, local_account_id, local_device, parameters)?;
    create_audio_session_proof(
        local_device,
        &snapshot.local_manifest,
        parameters,
        transcript,
        HandshakeRole::RESPONDER,
        exporter,
        None,
    )
    .map_err(|_| AudioHandshakeError::InvalidProof)
}

/// Verifies the caller's proof of an admitted ring and grants the session.
pub(super) fn authorize_ring_initiator(
    app: Arc<HubApp>,
    local_account_id: AccountId,
    local_device: Arc<DeviceKeyBundle>,
    peer: AuthenticatedTransportPeer,
    transcript: &AudioSessionTranscript,
    exporter: &AudioSessionExporterSecret,
    proof: &AudioSessionProof,
) -> Result<HubAudioAuthority, AudioHandshakeError> {
    let parameters = transcript.hello_transcript.initiator_hello.parameters;
    let snapshot = admit_ring(&app, local_account_id, &local_device, parameters)?;
    if peer.endpoint_id() != snapshot.peer_entry.iroh_endpoint_id {
        return Err(AudioHandshakeError::EndpointOrRoleMismatch);
    }
    verify_audio_session_proof(
        parameters,
        transcript,
        HandshakeRole::INITIATOR,
        exporter,
        &snapshot.peer_manifest,
        proof,
    )
    .map_err(|_| AudioHandshakeError::InvalidProof)?;
    let secret = proof
        .unsigned
        .admission_secret
        .as_ref()
        .ok_or(AudioHandshakeError::InvalidProof)?;
    if derive_audio_admission_capability_id(secret) != parameters.admission_capability_id {
        return Err(AudioHandshakeError::InvalidProof);
    }
    Ok(snapshot.authority(app, local_account_id, local_device))
}

/// The caller's side of one ring's handshake (see the module doc).
pub(crate) struct RingInitiatorAuthService {
    app: Arc<HubApp>,
    local_account_id: AccountId,
    local_device: Arc<DeviceKeyBundle>,
    peer_account_id: AccountId,
    peer_device: (DeviceId, u32),
    parameters: AudioSessionParameters,
    admission_secret: AudioAdmissionSecret,
}

impl RingInitiatorAuthService {
    /// The ring's authority now, which must still derive exactly the
    /// parameters this ring offered.
    fn current(
        &self,
        parameters: AudioSessionParameters,
    ) -> Result<RingSnapshot, AudioHandshakeError> {
        if parameters != self.parameters {
            return Err(AudioHandshakeError::Rejected("audio session changed"));
        }
        let snapshot = load_ring_snapshot(
            &self.app,
            self.local_account_id,
            &self.local_device,
            self.peer_account_id,
            self.peer_device,
        )
        .map_err(handshake_admission_error)?;
        if ring_parameters(snapshot.local(), snapshot.peer(), RingTerms::of(parameters))
            != Some(parameters)
        {
            return Err(AudioHandshakeError::Rejected("audio authority changed"));
        }
        Ok(snapshot)
    }

    fn authority(&self, snapshot: &RingSnapshot) -> HubAudioAuthority {
        snapshot.authority(
            Arc::clone(&self.app),
            self.local_account_id,
            Arc::clone(&self.local_device),
        )
    }
}

impl AudioSessionInitiatorAuth for RingInitiatorAuthService {
    type Authorization = HubAudioAuthority;
    type Attempt = HubAudioHandshakeAttempt;

    async fn begin_initiator(
        &self,
        initiator: &AudioSessionHello,
    ) -> Result<Self::Attempt, AudioHandshakeError> {
        let snapshot = self.current(initiator.parameters)?;
        Ok(HubAudioHandshakeAttempt {
            authority: self.authority(&snapshot),
        })
    }

    async fn authorize_responder(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
        proof: &AudioSessionProof,
    ) -> Result<Self::Authorization, AudioHandshakeError> {
        let parameters = transcript.hello_transcript.initiator_hello.parameters;
        let snapshot = self.current(parameters)?;
        if peer.endpoint_id() != snapshot.peer_entry.iroh_endpoint_id {
            return Err(AudioHandshakeError::EndpointOrRoleMismatch);
        }
        verify_audio_session_proof(
            parameters,
            transcript,
            HandshakeRole::RESPONDER,
            exporter,
            &snapshot.peer_manifest,
            proof,
        )
        .map_err(|_| AudioHandshakeError::InvalidProof)?;
        Ok(self.authority(&snapshot))
    }

    async fn prove_initiator(
        &self,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
    ) -> Result<AudioSessionProof, AudioHandshakeError> {
        let parameters = transcript.hello_transcript.initiator_hello.parameters;
        let snapshot = self.current(parameters)?;
        create_audio_session_proof(
            &self.local_device,
            &snapshot.local_manifest,
            parameters,
            transcript,
            HandshakeRole::INITIATOR,
            exporter,
            Some(&self.admission_secret),
        )
        .map_err(|_| AudioHandshakeError::InvalidProof)
    }
}

/// What a ring's caller chooses; every other parameter follows from the two
/// devices and the fixed DM call terms.
#[derive(Clone, Copy)]
struct RingTerms {
    call_id: AudioSessionId,
    offer_packet_id: PacketId,
    admission_capability_id: CapabilityId,
    transport_epoch: u32,
    accepted_at_ms: u64,
}

impl RingTerms {
    const fn of(parameters: AudioSessionParameters) -> Self {
        Self {
            call_id: parameters.context.session_id,
            offer_packet_id: parameters.offer_packet_id,
            admission_capability_id: parameters.admission_capability_id,
            transport_epoch: parameters.transport_epoch,
            accepted_at_ms: parameters.accepted_at_ms,
        }
    }
}

/// A ring's parameters from `offerer` to `answerer` under `terms`: a DIRECT
/// session at the default bitrate and the longest duration a call may last.
/// `None` when the deadline overflows.
fn ring_parameters(
    offerer: (&DeviceManifest, &ActiveDeviceEntry),
    answerer: (&DeviceManifest, &ActiveDeviceEntry),
    terms: RingTerms,
) -> Option<AudioSessionParameters> {
    let offerer_participant =
        participant(offerer.0, offerer.1.device_id, offerer.1.device_generation);
    let answerer_participant = participant(
        answerer.0,
        answerer.1.device_id,
        answerer.1.device_generation,
    );
    Some(AudioSessionParameters {
        context: AudioSessionContext {
            session_id: terms.call_id,
            offerer: offerer_participant,
            answerer: answerer_participant,
            scope: AudioScope {
                kind: AudioScopeKind::DIRECT,
                room_id: None,
                room_authority: None,
            },
            codec_profile: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
            channels: AUDIO_CHANNELS,
            sample_rate_hz: AUDIO_SAMPLE_RATE_HZ,
            frame_duration_ms: AUDIO_FRAME_DURATION_MS,
            min_bitrate_bps: AUDIO_MIN_BITRATE_BPS,
            max_bitrate_bps: AUDIO_MAX_BITRATE_BPS,
            max_duration_ms: AUDIO_MAX_DURATION_MS,
        },
        offer_packet_id: terms.offer_packet_id,
        admission_capability_id: terms.admission_capability_id,
        offerer: AudioSessionParticipantBinding {
            participant: offerer_participant,
            endpoint_id: offerer.1.iroh_endpoint_id,
        },
        answerer: AudioSessionParticipantBinding {
            participant: answerer_participant,
            endpoint_id: answerer.1.iroh_endpoint_id,
        },
        selected_bitrate_bps: hub_audio::INITIAL_BITRATE_BPS,
        transport_epoch: terms.transport_epoch,
        accepted_at_ms: terms.accepted_at_ms,
        absolute_deadline_ms: terms.accepted_at_ms.checked_add(AUDIO_MAX_DURATION_MS)?,
    })
}

fn participant(
    manifest: &DeviceManifest,
    device_id: DeviceId,
    device_generation: u32,
) -> AudioParticipant {
    AudioParticipant {
        account_id: manifest.id_body.account_id,
        device_id,
        device_generation,
        manifest_id: manifest.manifest_id,
    }
}

/// 32 fresh random bytes, never all zero.
fn fresh_secret() -> Result<[u8; 32], AudioRuntimeError> {
    let mut bytes = [0_u8; 32];
    OsEntropy.fill(&mut bytes)?;
    if bytes.iter().all(|byte| *byte == 0) {
        return Err(AudioRuntimeError::InvalidEntropy);
    }
    Ok(bytes)
}
