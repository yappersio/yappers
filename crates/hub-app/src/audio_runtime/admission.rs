use std::sync::Arc;

use hub_core::{
    account_view::AccountViewCheckpoint,
    audio::{AUDIO_ACCEPT_CONTENT_TYPE, AudioAccept, AudioScopeKind},
    audio_session::{
        AudioSessionHello, AudioSessionParameters, AudioSessionParticipantBinding,
        AudioSessionRole as HandshakeRole, AudioSessionTranscript,
    },
    codec::decode_canonical_body,
    ids::{AccountId, AudioSessionId},
    manifest::{ActiveDeviceEntry, DeviceManifest},
    wire::{
        AudioAdmissionSecret, AudioSessionNonce, ContactState, PacketKind, PayloadClass,
        WireVersion,
    },
};
use hub_crypto::{DeviceKeyBundle, decrypt_verified_packet};
use hub_net::live_audio::AudioHandshakeError;
use hub_store::{AudioSessionRecord, AudioSessionRole, AudioSessionState};

use super::{AudioRuntimeError, HubAudioAuthority};
use crate::HubApp;

pub(super) struct AdmissionSnapshot {
    pub(super) local_account_id: AccountId,
    pub(super) local_role: AudioSessionRole,
    pub(super) record: AudioSessionRecord,
    pub(super) local_manifest: DeviceManifest,
    pub(super) peer_manifest: DeviceManifest,
    pub(super) offerer_entry: ActiveDeviceEntry,
    pub(super) answerer_entry: ActiveDeviceEntry,
}

impl AdmissionSnapshot {
    pub(super) fn authority(
        &self,
        app: Arc<HubApp>,
        local_device: Arc<DeviceKeyBundle>,
    ) -> HubAudioAuthority {
        HubAudioAuthority {
            app,
            local_account_id: self.local_account_id,
            local_role: self.local_role,
            accepted_record: self.record,
            local_device,
            peer_account_id: self.peer_account_id(),
            peer_device: self.peer_entry().clone(),
        }
    }

    fn peer_account_id(&self) -> AccountId {
        match self.local_role {
            AudioSessionRole::Offerer => self.record.context.answerer.account_id,
            AudioSessionRole::Answerer => self.record.context.offerer.account_id,
        }
    }

    fn peer_entry(&self) -> &ActiveDeviceEntry {
        match self.local_role {
            AudioSessionRole::Offerer => &self.answerer_entry,
            AudioSessionRole::Answerer => &self.offerer_entry,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum AdmissionPhase {
    Start,
    Established,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum AdmissionError {
    Changed,
    Unavailable,
}

pub(super) fn load_snapshot(
    app: &HubApp,
    local_account_id: AccountId,
    session_id: AudioSessionId,
    local_role: AudioSessionRole,
    now_ms: u64,
    phase: AdmissionPhase,
) -> Result<AdmissionSnapshot, AdmissionError> {
    let record = app
        .store()
        .audio_sessions()
        .get(local_account_id, session_id)
        .map_err(|_| AdmissionError::Unavailable)?
        .ok_or(AdmissionError::Changed)?;
    let acceptance = record.acceptance.ok_or(AdmissionError::Changed)?;
    let deadline_ms = record.deadline_ms.ok_or(AdmissionError::Changed)?;
    if record.local_account_id != local_account_id
        || record.session_id != session_id
        || record.role != local_role
        || record.state != AudioSessionState::Accepted
        || record.stop.is_some()
        || deadline_ms <= now_ms
        || matches!(phase, AdmissionPhase::Start)
            && (record.offer_expires_at_ms <= now_ms || acceptance.expires_at_ms <= now_ms)
    {
        return Err(AdmissionError::Changed);
    }

    let local_checkpoint = app
        .store()
        .account_views()
        .load_current_checkpoint(local_account_id)
        .map_err(|_| AdmissionError::Unavailable)?
        .ok_or(AdmissionError::Changed)?;
    let local_manifest = local_checkpoint.snapshot.id_body.manifest.clone();
    let trusted_local = app
        .store()
        .manifests()
        .get_trusted(local_account_id, local_manifest.manifest_id)
        .map_err(|_| AdmissionError::Unavailable)?
        .ok_or(AdmissionError::Changed)?;
    let local_frontier = app
        .store()
        .governance()
        .frontier(local_account_id)
        .map_err(|_| AdmissionError::Unavailable)?;
    if trusted_local != local_manifest
        || local_frontier.as_slice() != local_manifest.id_body.governance_heads.as_slice()
    {
        return Err(AdmissionError::Changed);
    }

    let peer_account_id = peer_account(record.context, local_role);
    require_scope_authority(app, &local_checkpoint, &record, peer_account_id)?;
    let peer_manifest = app
        .store()
        .hub_cards()
        .current(peer_account_id)
        .map_err(|_| AdmissionError::Unavailable)?
        .ok_or(AdmissionError::Changed)?
        .manifest()
        .clone();

    let (offerer_manifest, answerer_manifest) = match local_role {
        AudioSessionRole::Offerer => (&local_manifest, &peer_manifest),
        AudioSessionRole::Answerer => (&peer_manifest, &local_manifest),
    };
    if offerer_manifest.id_body.account_id != record.context.offerer.account_id
        || offerer_manifest.manifest_id != record.context.offerer.manifest_id
        || answerer_manifest.id_body.account_id != record.context.answerer.account_id
        || answerer_manifest.manifest_id != record.context.answerer.manifest_id
    {
        return Err(AdmissionError::Changed);
    }
    let offerer_entry = exact_active_device(offerer_manifest, record.context.offerer)?;
    let answerer_entry = exact_active_device(answerer_manifest, record.context.answerer)?;
    Ok(AdmissionSnapshot {
        local_account_id,
        local_role,
        record,
        local_manifest,
        peer_manifest,
        offerer_entry,
        answerer_entry,
    })
}

fn require_scope_authority(
    app: &HubApp,
    local_checkpoint: &AccountViewCheckpoint,
    record: &AudioSessionRecord,
    peer_account_id: AccountId,
) -> Result<(), AdmissionError> {
    match record.context.scope.kind {
        AudioScopeKind::DIRECT => {
            let accepted = local_checkpoint
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .binary_search_by_key(&peer_account_id, |contact| contact.peer_account)
                .ok()
                .is_some_and(|index| {
                    local_checkpoint.snapshot.id_body.contacts.as_slice()[index].state
                        == ContactState::ACCEPTED
                });
            if accepted {
                Ok(())
            } else {
                Err(AdmissionError::Changed)
            }
        }
        AudioScopeKind::ROOM => {
            let room_id = record
                .context
                .scope
                .room_id
                .ok_or(AdmissionError::Changed)?;
            let reference = record
                .context
                .scope
                .room_authority
                .ok_or(AdmissionError::Changed)?;
            let room = app
                .current_room_authority(room_id)
                .map_err(|_| AdmissionError::Unavailable)?;
            let state = room.core().governance().state();
            if state.is_banned(record.context.offerer.account_id)
                || state.is_banned(record.context.answerer.account_id)
                || !state.is_member(record.context.offerer.account_id)
                || !state.is_member(record.context.answerer.account_id)
            {
                return Err(AdmissionError::Changed);
            }
            let heads = room.core().authority_heads();
            let current = match heads {
                [] => reference.epoch == 0 && reference.governance_operation_id.is_none(),
                [head] => {
                    reference.epoch == head.logical_height
                        && reference.governance_operation_id == Some(head.operation_id)
                }
                _ => false,
            };
            if current {
                Ok(())
            } else {
                Err(AdmissionError::Changed)
            }
        }
        _ => Err(AdmissionError::Changed),
    }
}

fn peer_account(
    context: hub_core::audio::AudioSessionContext,
    role: AudioSessionRole,
) -> AccountId {
    match role {
        AudioSessionRole::Offerer => context.answerer.account_id,
        AudioSessionRole::Answerer => context.offerer.account_id,
    }
}

fn exact_active_device(
    manifest: &DeviceManifest,
    participant: hub_core::audio::AudioParticipant,
) -> Result<ActiveDeviceEntry, AdmissionError> {
    manifest
        .validate_integrity()
        .map_err(|_| AdmissionError::Changed)?;
    let entry = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == participant.device_id
                && entry.device_generation == participant.device_generation
        })
        .cloned()
        .ok_or(AdmissionError::Changed)?;
    Ok(entry)
}

pub(super) fn require_local_device(
    snapshot: &AdmissionSnapshot,
    local_device: &DeviceKeyBundle,
) -> Result<(), AudioRuntimeError> {
    let entry = match snapshot.local_role {
        AudioSessionRole::Offerer => &snapshot.offerer_entry,
        AudioSessionRole::Answerer => &snapshot.answerer_entry,
    };
    if entry.device_id != local_device.device_id()
        || entry.device_generation != local_device.generation()
        || entry.signing_public_key != local_device.signing_key().public_key()
        || entry.encryption_public_key != local_device.encryption_key().public_key()
    {
        return Err(AudioRuntimeError::LocalDeviceAuthorityChanged);
    }
    Ok(())
}

pub(super) fn recover_admission_secret(
    app: &HubApp,
    snapshot: &AdmissionSnapshot,
    local_device: &DeviceKeyBundle,
    now_ms: u64,
) -> Result<AudioAdmissionSecret, AudioRuntimeError> {
    let acceptance = snapshot
        .record
        .acceptance
        .ok_or(AudioRuntimeError::SessionAuthorityChanged)?;
    let packet = app
        .store()
        .inbox()
        .lookup_packet(acceptance.packet_id)?
        .ok_or(AudioRuntimeError::AcceptedPacketUnavailable)?;
    if packet.packet_id != acceptance.packet_id
        || packet.from_account != snapshot.record.context.answerer.account_id
        || packet.from_device != snapshot.record.context.answerer.device_id
        || packet.from_device_generation != snapshot.record.context.answerer.device_generation
        || packet.to_account != snapshot.record.context.offerer.account_id
        || packet.sender_manifest_id != snapshot.record.context.answerer.manifest_id
        || packet.recipient_manifest_id != snapshot.record.context.offerer.manifest_id
        || packet.kind != PacketKind::GENERIC
        || packet.content_type.as_str() != AUDIO_ACCEPT_CONTENT_TYPE
        || packet.schema_version != 1
        || packet.payload_class != PayloadClass::SESSION_CONTROL
    {
        return Err(AudioRuntimeError::AcceptedPacketMismatch);
    }
    let (_, plaintext) = decrypt_verified_packet(
        local_device,
        &snapshot.local_manifest,
        &snapshot.peer_manifest,
        &packet,
        now_ms,
    )?;
    let accept = decode_canonical_body::<AudioAccept>(&plaintext)?;
    if !accept_matches_record(accept, snapshot.record) {
        return Err(AudioRuntimeError::AcceptedPacketMismatch);
    }
    Ok(accept.admission_secret)
}

fn accept_matches_record(accept: AudioAccept, record: AudioSessionRecord) -> bool {
    let Some(stored) = record.acceptance else {
        return false;
    };
    accept.context == record.context
        && accept.offer_packet_id == record.offer_packet_id
        && accept.selected_bitrate_bps == stored.selected_bitrate_bps
        && accept.admission_capability_id() == stored.admission_capability_id
        && accept.created_at_ms == stored.created_at_ms
        && accept.expires_at_ms == stored.expires_at_ms
}

pub(super) fn expected_hello(
    snapshot: &AdmissionSnapshot,
    role: HandshakeRole,
    connection_nonce: AudioSessionNonce,
    transport_epoch: u32,
) -> AudioSessionHello {
    AudioSessionHello {
        version: WireVersion::new(),
        role,
        parameters: expected_parameters(snapshot, transport_epoch),
        connection_nonce,
    }
}

fn expected_parameters(
    snapshot: &AdmissionSnapshot,
    transport_epoch: u32,
) -> AudioSessionParameters {
    let acceptance = snapshot
        .record
        .acceptance
        .expect("admission snapshots always contain acceptance");
    AudioSessionParameters {
        context: snapshot.record.context,
        offer_packet_id: snapshot.record.offer_packet_id,
        admission_capability_id: acceptance.admission_capability_id,
        offerer: participant_binding(snapshot.record.context.offerer, &snapshot.offerer_entry),
        answerer: participant_binding(snapshot.record.context.answerer, &snapshot.answerer_entry),
        selected_bitrate_bps: acceptance.selected_bitrate_bps,
        transport_epoch,
        accepted_at_ms: acceptance.created_at_ms,
        absolute_deadline_ms: snapshot
            .record
            .deadline_ms
            .expect("admission snapshots always contain deadline"),
    }
}

fn participant_binding(
    participant: hub_core::audio::AudioParticipant,
    entry: &ActiveDeviceEntry,
) -> AudioSessionParticipantBinding {
    AudioSessionParticipantBinding {
        participant,
        endpoint_id: entry.iroh_endpoint_id,
    }
}

#[cfg(test)]
mod tests;

pub(super) fn require_exact_hello(
    snapshot: &AdmissionSnapshot,
    hello: &AudioSessionHello,
    role: HandshakeRole,
    transport_epoch: u32,
) -> Result<(), AudioHandshakeError> {
    if expected_hello(snapshot, role, hello.connection_nonce, transport_epoch) != *hello {
        return Err(AudioHandshakeError::Rejected("audio session mismatch"));
    }
    Ok(())
}

pub(super) fn require_current_transcript(
    snapshot: &AdmissionSnapshot,
    transcript: &AudioSessionTranscript,
    transport_epoch: u32,
) -> Result<(), AudioHandshakeError> {
    require_exact_hello(
        snapshot,
        &transcript.hello_transcript.initiator_hello,
        HandshakeRole::INITIATOR,
        transport_epoch,
    )?;
    require_exact_hello(
        snapshot,
        &transcript.hello_transcript.responder_hello,
        HandshakeRole::RESPONDER,
        transport_epoch,
    )
}
