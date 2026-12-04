//! Portable decision authorship precedes the existing relationship verifier and durable ACK effects.
//! Cached verified governance supplies the same decision evidence used by live ingress; no dial occurs here.
use crate::{
    FriendIngressError, FriendRequestIngress, HubApp,
    friend_ingress::{IngressAdmission, ReceivedControlSource},
};
use hub_core::{
    friend::FriendDecisionBody,
    ids::AccountId,
    mailbox::{copy::CopyHeader, ids::StoreId, inspect::InspectedInner},
    packet::PacketEnvelope,
    sender_authority::{
        ArtifactAuthorityCarrier, ArtifactAuthorityEvidenceSource, ArtifactAuthorityPageSequence,
        FinalizedArtifactAuthorityEvidence, prepare_packet_authority,
    },
    wire::WireVersion,
};
use hub_crypto::{
    DeviceKeyBundle,
    mailbox::{AuthenticatedArtifact, verify_packet_artifact},
};
use hub_store::mailbox::{
    MailboxError, MailboxResult,
    control::{ReceiveKeyMaterial, certified_revocation},
};
use std::sync::Arc;

#[allow(clippy::too_many_arguments)]
pub(super) fn receive(
    app: &Arc<HubApp>,
    device: &Arc<DeviceKeyBundle>,
    source: StoreId,
    header: &CopyHeader,
    inner: &InspectedInner,
    keys: &ReceiveKeyMaterial,
    packet: &PacketEnvelope,
    now: u64,
) -> MailboxResult<IngressAdmission> {
    if header.not_after != inner.not_after() {
        return Err(MailboxError::ImmutableConflict);
    }
    let mut bound = false;
    for key in keys.copy_keys() {
        bound |= key.store() == source
            && key.grant() == header.grant_id
            && key.derived_copy_id(packet.delivery_id, packet.delivery_revision, inner.kind())?
                == header.copy_id;
    }
    if !bound {
        return Err(MailboxError::ImmutableConflict);
    }
    let portable = verify_author(app, keys, inner, packet)?;
    let account = packet.to_account;
    let (carrier, finalized) = authority(app, account, keys.peer(), packet)?;
    let authority = app
        .current_manifest_authority(account)
        .map_err(|_| MailboxError::PendingAuthority)?;
    let ingress =
        FriendRequestIngress::new_with_authority(Arc::clone(app), Arc::clone(device), authority)
            .map_err(map_error)?;
    ingress
        .receive_recorded_receipt(
            ReceivedControlSource::Portable(&portable),
            hub_net::FriendControlBody::decision(FriendDecisionBody {
                version: WireVersion::new(),
                authority: carrier,
                packet: packet.clone(),
                ext: Default::default(),
            }),
            &finalized,
            now,
        )
        .map_err(map_error)?;
    let durable = app
        .store()
        .inbox()
        .lookup_authoritative_receipt_for_exact_envelope(
            packet,
            account,
            device.device_id(),
            device.generation(),
        )?
        .is_some();
    Ok(if durable {
        IngressAdmission::Admitted
    } else {
        IngressAdmission::RefusedAtLimit
    })
}

fn verify_author(
    app: &HubApp,
    keys: &ReceiveKeyMaterial,
    inner: &InspectedInner,
    packet: &PacketEnvelope,
) -> MailboxResult<hub_crypto::mailbox::VerifiedPacketArtifact> {
    let evidence = inner
        .authority()
        .ok_or(MailboxError::PendingAuthority)?
        .decode()?;
    let certificate = evidence.certificate.decode()?;
    let account = packet.to_account;
    let witness = app.store().mailbox().control_authority_snapshot(
        account,
        keys.peer(),
        certificate.device_id,
        certificate.device_generation,
    )?;
    let revoked = witness.is_some_and(|witness| witness.known_revoked());
    match verify_packet_artifact(
        &evidence,
        inner.artifact(),
        keys.peer(),
        account,
        certified_revocation(&certificate, revoked),
    )? {
        AuthenticatedArtifact::Unknown(value) => Err(MailboxError::Unsupported(value.unknown())),
        AuthenticatedArtifact::Known(artifact) => Ok(artifact),
    }
}
fn authority(
    app: &HubApp,
    account: AccountId,
    peer: AccountId,
    packet: &PacketEnvelope,
) -> MailboxResult<(ArtifactAuthorityCarrier, FinalizedArtifactAuthorityEvidence)> {
    let current = app
        .store()
        .mailbox()
        .load_control_authority(account, peer)?
        .ok_or(MailboxError::PendingAuthority)?;
    // Blocker 2, option C: a named manifest below the peer's base checkpoint -- or unknown
    // while a base exists -- is carried as the current, checkpoint-rooted manifest, and the
    // evaluation checks the author against the checkpoint, as a live sender's evidence would be.
    let governance = hub_viewbase::validate_complete_governance(peer, current.operations())
        .map_err(|_| MailboxError::PendingAuthority)?;
    let reduction = governance.reduction();
    let named = app
        .store()
        .manifests()
        .get_trusted(peer, packet.sender_manifest_id)
        .map_err(|_| MailboxError::PendingAuthority)?
        .filter(|manifest| !reduction.below_base(manifest.id_body.governance_heads.as_slice()));
    let manifest = match named {
        Some(manifest) => manifest,
        None if reduction.base_checkpoint.is_some() => governance
            .authority_snapshot()
            .map_err(|_| MailboxError::PendingAuthority)?
            .manifest()
            .clone(),
        None => return Err(MailboxError::PendingAuthority),
    };
    let source = ArtifactAuthorityEvidenceSource::new(
        manifest,
        Arc::from(current.operations().to_vec()),
        None,
    )
    .map_err(|_| MailboxError::PendingAuthority)?;
    let (carrier, plan) = prepare_packet_authority(packet, source, None)
        .map_err(|_| MailboxError::InvalidInput("decision authority binding"))?
        .into_parts();
    let mut sequence = ArtifactAuthorityPageSequence::new(&carrier)
        .map_err(|_| MailboxError::InvalidInput("decision authority framing"))?;
    let mut cursor = plan.cursor();
    while let Some(page) = cursor
        .next_page()
        .map_err(|_| MailboxError::PendingAuthority)?
    {
        sequence
            .accept_page(&page)
            .map_err(|_| MailboxError::PendingAuthority)?;
    }
    sequence
        .accept_eof()
        .map_err(|_| MailboxError::PendingAuthority)?;
    let finalized = sequence
        .finalize()
        .map_err(|_| MailboxError::PendingAuthority)?;
    Ok((carrier, finalized))
}

fn map_error(error: FriendIngressError) -> MailboxError {
    tracing::debug!(?error, "mailbox decision rejected or deferred");
    if error.admission_changed() {
        return MailboxError::PendingAuthority;
    }
    match error {
        FriendIngressError::Canonical(error) => error.into(),
        FriendIngressError::RemoteCrypto(error)
        | FriendIngressError::PersistedReceiptCrypto(error) => error.into(),
        FriendIngressError::Inbox(error) => error.into(),
        FriendIngressError::PeerAuthorityUnavailable
        | FriendIngressError::AccountView(_)
        | FriendIngressError::Publication(_)
        | FriendIngressError::LocalAuthority(_)
        | FriendIngressError::ArtifactAuthority(_) => MailboxError::PendingAuthority,
        _ => MailboxError::InvalidInput("friend decision is not admissible"),
    }
}
