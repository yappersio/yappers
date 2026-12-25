//! #182: request, approve, decline and stop one friend's copy of a DM conversation.
//!
//! This module owns the friend-side policy and the requester's outgoing row. The wire types
//! live in `hub_core::dm_history_share`; the rows live in `hub_store::dm_history_share`. The
//! serving protocol and the pull are separate slices.
//!
//! A request is receipted whatever happens; every refused or duplicate ask leaves the friend's
//! prompt as it was. A decline never travels to the requester, so the two sides cannot be told
//! apart by a packet, a close code or timing.

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    dm_history_share::{
        DM_HISTORY_SHARE_MAX_DAYS, DmHistoryShareDecision, DmHistoryShareDecisionCode,
        DmHistoryShareGrantPacket, DmHistoryShareGrantUnsigned, DmHistoryShareRequest,
        DmHistoryShareShapeError,
    },
    ids::{AccountId, DeviceId},
    limits::DM_HISTORY_SHARE_GRANT_LIFETIME_MS,
    manifest::DeviceManifest,
    wire::{ContentType, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropySource};
use hub_store::{
    IncomingShare, IncomingShareState, OutgoingShare, OutgoingShareState, SHARE_ASK_LIFETIME_MS,
    incoming_share_blocks, outgoing_share_blocks,
};

use crate::HubApp;

mod policy;
pub(crate) use policy::DmHistoryShareRate;
pub(crate) mod pull;
pub use pull::DmHistoryShareRuntime;
mod serve;
pub use serve::DmHistoryShareHandler;
#[cfg(test)]
mod backup_tests;
#[cfg(test)]
mod requester_tests;
#[cfg(test)]
mod serve_tests;

/// A prompt a friend never answers disappears after this long.
pub const PROMPT_LIFETIME_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
/// The requester's own ask expires with no grant after this long.
pub const ASK_LIFETIME_MS: u64 = SHARE_ASK_LIFETIME_MS;

/// The range a grant covers, from the approving device's clock.
#[must_use]
pub fn grant_since_ms(days: u32, until_ms: u64) -> u64 {
    if days == 0 {
        0
    } else {
        until_ms.saturating_sub(u64::from(days).saturating_mul(86_400_000))
    }
}

/// Whether a pending prompt is still worth showing.
#[must_use]
pub fn prompt_is_live(row: &IncomingShare, now_ms: u64) -> bool {
    row.state == IncomingShareState::Pending
        && now_ms < row.received_at_ms.saturating_add(PROMPT_LIFETIME_MS)
}

/// Whether `row` is a prompt the person here can still say yes to: it is live, its account is a
/// current friend and the device that asked is still one of that friend's devices. What a card or
/// the bell shows, so neither offers a request [`approve`] would refuse.
pub fn prompt_stands(
    app: &HubApp,
    row: &IncomingShare,
    now_ms: u64,
) -> Result<bool, DmHistoryShareError> {
    Ok(prompt_is_live(row, now_ms)
        && contact_is_friend(app, row.account_id, row.peer_account_id)?
        && requester_is_active(app, row)? == Some(true))
}

/// The state a stored outgoing row reads as now: an unanswered ask expires after
/// [`ASK_LIFETIME_MS`] even though its row still says `asked`.
#[must_use]
pub fn outgoing_state_at(row: &OutgoingShare, now_ms: u64) -> OutgoingShareState {
    if row.state == OutgoingShareState::Asked
        && now_ms >= row.asked_at_ms.saturating_add(ASK_LIFETIME_MS)
    {
        OutgoingShareState::Expired
    } else {
        row.state
    }
}

/// Plans the row for a decoded friend request that already passed the accepted-contact gates.
/// The row is applied in the packet receipt's own commit; a row that appeared meanwhile wins.
pub(crate) fn plan_request(
    app: &HubApp,
    local_account: AccountId,
    from_account: AccountId,
    from_device: DeviceId,
    from_device_generation: u32,
    plaintext: &[u8],
    now_ms: u64,
) -> Result<Option<IncomingShare>, DmHistoryShareError> {
    let request = decode_canonical_body::<DmHistoryShareRequest>(plaintext)?;
    request.validate_shape()?;
    let incoming = app
        .store()
        .dm_history_share_incoming(local_account, from_account)?;
    if let Some(row) = &incoming {
        if row.request_id == request.request_id {
            return Ok(None);
        }
        if incoming_share_blocks(row, now_ms) {
            // A prompt whose device the friend has removed can never be approved, so it does not
            // hold back the request of the device that took its place.
            if row.state != IncomingShareState::Pending
                || requester_is_active(app, row)? != Some(false)
            {
                return Ok(None);
            }
            app.store().drop_pending_dm_history_share_request(
                local_account,
                from_account,
                row.request_id,
            )?;
        }
    }
    Ok(Some(IncomingShare {
        account_id: local_account,
        peer_account_id: from_account,
        request_id: request.request_id,
        days: request.days,
        requester_device_id: from_device,
        requester_device_generation: from_device_generation,
        received_at_ms: now_ms,
        state: IncomingShareState::Pending,
        decided_at_ms: None,
        grant_expires_at_ms: None,
    }))
}

/// #182: a grant must start after the standing friendship and after the last block this
/// account lifted; an old grant from before an unfriend, a re-friend or a block cycle is dead.
/// Compared strictly and failed closed. The friendship starts at its earliest standing
/// acceptance: a later one only re-synced the same friendship (a restored device's relink
/// request), and must not void a grant issued before it (real-network rank 38).
pub(crate) fn grant_after_friendship(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
    issued_at_ms: u64,
) -> Result<bool, DmHistoryShareError> {
    let friendships =
        crate::relationship_authoring::standing_friendships(app, local_account, peer_account)
            .map_err(|_| DmHistoryShareError::Gone)?;
    if friendships.is_empty() {
        return Ok(false);
    }
    let mut accepted_at_ms = Vec::with_capacity(friendships.len());
    for (event_id, _) in friendships {
        let Some(event) = app
            .store()
            .relationships()
            .load_event(local_account, event_id)?
        else {
            // A standing acceptance whose event is missing here is not a grant we can judge.
            return Ok(false);
        };
        accepted_at_ms.push(event.unsigned.id_body.created_at_ms);
    }
    let lifted_at_ms = app
        .store()
        .account_block_intervals(local_account, peer_account)?
        .into_iter()
        .filter_map(|interval| interval.unblocked_at_ms)
        .max()
        .unwrap_or(0);
    Ok(issued_within_friendship(
        issued_at_ms,
        &accepted_at_ms,
        lifted_at_ms,
    ))
}

/// Whether a grant issued at `issued_at_ms` belongs to the standing friendship whose
/// acceptances were signed at `accepted_at_ms`: after the earliest of them (the friendship's
/// start; later ones re-synced it) and after the last lifted block. No acceptance, no grant.
fn issued_within_friendship(issued_at_ms: u64, accepted_at_ms: &[u64], lifted_at_ms: u64) -> bool {
    accepted_at_ms
        .iter()
        .min()
        .is_some_and(|started| issued_at_ms > *started && issued_at_ms > lifted_at_ms)
}

#[cfg(test)]
mod friendship_start_tests {
    use super::issued_within_friendship;

    /// A re-sync acceptance after the grant (a restored device's relink) keeps it; a grant from
    /// before the friendship began, before a lifted block, or with no standing friendship is
    /// dead.
    #[test]
    fn a_grant_counts_from_the_friendships_first_standing_acceptance() {
        assert!(issued_within_friendship(2_000, &[1_000, 3_000], 0));
        assert!(!issued_within_friendship(900, &[1_000, 3_000], 0));
        assert!(!issued_within_friendship(1_000, &[1_000], 0));
        assert!(!issued_within_friendship(2_000, &[1_000], 2_500));
        assert!(!issued_within_friendship(2_000, &[], 0));
    }
}

/// Plans the row for a decoded grant packet after the packet's contact and signature gates. The
/// row is applied in the packet receipt's own commit; a cancel or newer request wins.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_grant(
    app: &HubApp,
    local_account: AccountId,
    local_device: DeviceId,
    local_generation: u32,
    from_account: AccountId,
    from_manifest: &DeviceManifest,
    plaintext: &[u8],
    now_ms: u64,
) -> Result<GrantOutcome, DmHistoryShareError> {
    let packet = decode_canonical_body::<DmHistoryShareGrantPacket>(plaintext)?;
    packet.validate_shape()?;
    let grant = &packet.grant.unsigned;
    if grant.owner_account_id != from_account
        || grant.requester_account_id != local_account
        || grant.expires_at_ms <= now_ms
    {
        return Ok(GrantOutcome::Dropped);
    }
    let Some(device) = from_manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|device| {
            device.device_id == grant.signer_device_id
                && device.device_generation == grant.signer_device_generation
        })
    else {
        return Ok(GrantOutcome::Dropped);
    };
    if hub_crypto::verify_dm_history_share_grant_signature(device.signing_public_key, &packet.grant)
        .is_err()
    {
        return Ok(GrantOutcome::Dropped);
    }
    if grant.requester_device_id == local_device
        && grant.requester_device_generation == local_generation
    {
        let Some(mut row) = app
            .store()
            .dm_history_share_outgoing(local_account, from_account)?
        else {
            return Ok(GrantOutcome::Dropped);
        };
        // This device's own live ask names the grant: unfriending or blocking deletes the ask, so
        // the friendship stood since it was made, and a re-sync acceptance after the grant was
        // signed (the friend answering a restored device's relink) does not void it (real
        // network rank 38). No friendship check is owed here.
        if row.request_id != grant.grant_id || row.state != OutgoingShareState::Asked {
            return Ok(GrantOutcome::Dropped);
        }
        row.grant = Some(packet.grant.clone());
        row.state = OutgoingShareState::Getting;
        row.estimate = (packet.estimated_entries != 0).then_some(packet.estimated_entries);
        return Ok(GrantOutcome::Ready(Box::new(row)));
    }
    // A grant naming another device of this account. This device drops it silently: it cannot
    // use a grant bound to another device, and the round keeps no security row for it.
    if !grant_after_friendship(app, local_account, from_account, grant.issued_at_ms)? {
        return Ok(GrantOutcome::Dropped);
    }
    let own = app.current_manifest_authority(local_account)?;
    let named_here = own
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|device| {
            device.device_id == grant.requester_device_id
                && device.device_generation == grant.requester_device_generation
        });
    Ok(if named_here {
        GrantOutcome::ElsewhereDevice(grant.requester_device_id)
    } else {
        GrantOutcome::Dropped
    })
}

/// What a verified grant means for this device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GrantOutcome {
    /// This device may pull the range; the row commits with the receipt.
    Ready(Box<OutgoingShare>),
    /// Another device of this account was named; the owner should be told.
    ElsewhereDevice(DeviceId),
    Dropped,
}

/// Asks `peer_account` for `days` of the conversation. Refused while a request to the same
/// contact is still asked or getting.
pub fn ask(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    peer_account: AccountId,
    days: u32,
    now_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<OutgoingShare, DmHistoryShareError> {
    if days > DM_HISTORY_SHARE_MAX_DAYS {
        return Err(DmHistoryShareError::InvalidDays);
    }
    if !contact_is_friend(app, local_account, peer_account)? {
        return Err(DmHistoryShareError::NotFriend);
    }
    if let Some(row) = app
        .store()
        .dm_history_share_outgoing(local_account, peer_account)?
        && outgoing_share_blocks(&row, now_ms)
    {
        return Err(DmHistoryShareError::Pending);
    }
    let mut request_id = [0_u8; 16];
    while request_id == [0; 16] {
        entropy
            .fill(&mut request_id)
            .map_err(|_| DmHistoryShareError::Entropy)?;
    }
    let request = DmHistoryShareRequest {
        version: WireVersion::new(),
        request_id,
        days,
        ext: Default::default(),
    };
    let plaintext = encode_canonical_body(&request)?;
    let authority = app.current_manifest_authority(local_account)?;
    let row = OutgoingShare {
        account_id: local_account,
        peer_account_id: peer_account,
        request_id,
        days,
        asked_at_ms: now_ms,
        state: OutgoingShareState::Asked,
        grant: None,
        server_device_id: None,
        cursor: None,
        imported: 0,
        estimate: None,
    };
    // The row and the packet are one committed intent; a row that started blocking meanwhile
    // wins and nothing is sent.
    match app.friend_packet_authoring().enqueue_expiring_with_request(
        device,
        authority,
        peer_account,
        ContentType::new(
            hub_core::dm_history_share::DM_HISTORY_SHARE_REQUEST_CONTENT_TYPE.to_owned(),
        )
        .map_err(|_| DmHistoryShareError::InvalidRequest)?,
        &plaintext,
        now_ms,
        now_ms.saturating_add(ASK_LIFETIME_MS),
        &row,
        entropy,
    ) {
        Ok(_) => {}
        Err(crate::friend_packet_authoring::FriendPacketAuthoringError::Outbox(
            hub_store::OutboxStoreError::MessageArchive(
                hub_store::MessageArchiveStoreError::ChangeRefused,
            ),
        )) => return Err(DmHistoryShareError::Pending),
        Err(crate::friend_packet_authoring::FriendPacketAuthoringError::ContactNotAccepted) => {
            return Err(DmHistoryShareError::NotFriend);
        }
        Err(error) => return Err(error.into()),
    }
    publish(app, local_account, peer_account);
    Ok(row)
}

/// Approves one pending request. The requesting device is checked against the requester's
/// current manifest first; the grant is bound to that exact device.
#[allow(clippy::too_many_arguments)]
pub fn approve(
    app: &HubApp,
    device: &DeviceKeyBundle,
    local_account: AccountId,
    local_endpoint: hub_core::ids::IrohEndpointId,
    peer_account: AccountId,
    request_id: [u8; 16],
    now_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<IncomingShare, DmHistoryShareError> {
    let mut row = pending_row(app, local_account, peer_account, request_id)?;
    friend_gate(app, local_account, local_endpoint, peer_account, Some(&row))?;
    // No friendship date is checked here: the grant is signed now, for a contact accepted now, so
    // it cannot predate the friendship. The check could only refuse a good request, when this
    // device lacks the stored acceptance or its clock is behind.
    let until_ms = now_ms;
    let since_ms = grant_since_ms(row.days, until_ms);
    let unsigned = DmHistoryShareGrantUnsigned {
        version: WireVersion::new(),
        grant_id: row.request_id,
        owner_account_id: local_account,
        signer_device_id: device.device_id(),
        signer_device_generation: device.generation(),
        requester_account_id: peer_account,
        requester_device_id: row.requester_device_id,
        requester_device_generation: row.requester_device_generation,
        since_ms,
        until_ms,
        issued_at_ms: until_ms,
        expires_at_ms: until_ms.saturating_add(DM_HISTORY_SHARE_GRANT_LIFETIME_MS),
        ext: Default::default(),
    };
    let grant = device.sign_dm_history_share_grant(unsigned)?;
    let estimate = app.store().message_archive().count_messages_between(
        local_account,
        peer_account,
        since_ms,
        until_ms,
    )?;
    let packet = DmHistoryShareGrantPacket {
        version: WireVersion::new(),
        grant,
        estimated_entries: estimate,
        ext: Default::default(),
    };
    let plaintext = encode_canonical_body(&packet)?;
    let authority = app.current_manifest_authority(local_account)?;
    row.state = IncomingShareState::Approved;
    row.decided_at_ms = Some(now_ms);
    row.grant_expires_at_ms = Some(packet.grant.unsigned.expires_at_ms);
    let decision = DmHistoryShareDecision {
        request_id,
        decision: DmHistoryShareDecisionCode::APPROVED,
        decided_at_ms: now_ms,
        ext: Default::default(),
    };
    // The row, its decision log entry and the grant packet are one committed intent: a crash
    // leaves either the pending row with nothing sent, or all three.
    app.friend_packet_authoring()
        .enqueue_expiring_with_approval(
            device,
            authority,
            peer_account,
            ContentType::new(
                hub_core::dm_history_share::DM_HISTORY_SHARE_GRANT_CONTENT_TYPE.to_owned(),
            )
            .map_err(|_| DmHistoryShareError::InvalidRequest)?,
            &plaintext,
            now_ms,
            packet.grant.unsigned.expires_at_ms,
            hub_store::DmHistoryShareApproval {
                row: &row,
                decision: &decision,
            },
            entropy,
        )?;
    publish(app, local_account, peer_account);
    Ok(row)
}

/// Declines one pending request. Nothing reaches the requester.
pub fn decline(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
    request_id: [u8; 16],
    now_ms: u64,
) -> Result<(), DmHistoryShareError> {
    let mut row = pending_row(app, local_account, peer_account, request_id)?;
    row.state = IncomingShareState::Declined;
    row.decided_at_ms = Some(now_ms);
    app.store().decline_dm_history_share_request(
        &row,
        &DmHistoryShareDecision {
            request_id,
            decision: DmHistoryShareDecisionCode::DECLINED,
            decided_at_ms: now_ms,
            ext: Default::default(),
        },
    )?;
    publish(app, local_account, peer_account);
    Ok(())
}

/// Stops serving one approved request.
pub fn stop(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
    now_ms: u64,
) -> Result<IncomingShare, DmHistoryShareError> {
    let mut row = app
        .store()
        .dm_history_share_incoming(local_account, peer_account)?
        .ok_or(DmHistoryShareError::Gone)?;
    if !matches!(
        row.state,
        IncomingShareState::Approved | IncomingShareState::Serving
    ) {
        return Err(DmHistoryShareError::Gone);
    }
    row.state = IncomingShareState::Stopped;
    row.decided_at_ms = Some(now_ms);
    app.store().stop_dm_history_share_request(
        &row,
        &DmHistoryShareDecision {
            request_id: row.request_id,
            decision: DmHistoryShareDecisionCode::STOPPED,
            decided_at_ms: now_ms,
            ext: Default::default(),
        },
    )?;
    publish(app, local_account, peer_account);
    Ok(row)
}

/// Forgets the outgoing row. What was already imported stays.
pub fn cancel(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), DmHistoryShareError> {
    app.store()
        .delete_dm_history_share_outgoing(local_account, peer_account)?;
    publish(app, local_account, peer_account);
    Ok(())
}

fn pending_row(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
    request_id: [u8; 16],
) -> Result<IncomingShare, DmHistoryShareError> {
    let row = app
        .store()
        .dm_history_share_incoming(local_account, peer_account)?
        .ok_or(DmHistoryShareError::Gone)?;
    if row.request_id != request_id || row.state != IncomingShareState::Pending {
        return Err(DmHistoryShareError::Gone);
    }
    Ok(row)
}

/// Whether `peer_account` is an accepted, unblocked contact of this account with a current
/// governance view: the same gate approving and serving use, for state reads that must not show
/// a former contact's row.
pub fn contact_is_friend(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<bool, DmHistoryShareError> {
    let Some(identity) = app.store().local_identity()? else {
        return Ok(false);
    };
    if identity.account_id() != local_account {
        return Ok(false);
    }
    match friend_gate(
        app,
        local_account,
        identity.iroh_endpoint_id(),
        peer_account,
        None,
    ) {
        Ok(()) => Ok(true),
        Err(DmHistoryShareError::NotFriend) => Ok(false),
        Err(error) => Err(error),
    }
}

fn friend_gate(
    app: &HubApp,
    local_account: AccountId,
    local_endpoint: hub_core::ids::IrohEndpointId,
    peer_account: AccountId,
    request: Option<&IncomingShare>,
) -> Result<(), DmHistoryShareError> {
    crate::profile_photo::participants(app, local_account, local_endpoint, peer_account, None)
        .map_err(|_| DmHistoryShareError::NotFriend)?;
    match request
        .map(|row| requester_is_active(app, row))
        .transpose()?
    {
        None | Some(Some(true)) => Ok(()),
        Some(Some(false)) => {
            tracing::info!("history share: the device that asked is no longer the friend's");
            Err(DmHistoryShareError::Gone)
        }
        Some(None) => Err(DmHistoryShareError::NotFriend),
    }
}

/// Whether the device that made the request `row` is one of its account's current devices; `None`
/// while this device holds no current manifest of that account. A grant binds the requesting
/// device's id and generation, so both must match.
fn requester_is_active(
    app: &HubApp,
    row: &IncomingShare,
) -> Result<Option<bool>, DmHistoryShareError> {
    let (snapshot, guard) = app
        .store()
        .peer_governance()
        .snapshot_with_guard(row.account_id, row.peer_account_id)?;
    if snapshot.is_none() {
        return Ok(None);
    }
    Ok(guard.current_manifest().map(|manifest| {
        manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == row.requester_device_id
                    && entry.device_generation == row.requester_device_generation
            })
    }))
}

fn publish(app: &HubApp, local_account: AccountId, peer_account: AccountId) {
    let _ = app.publish_state_invalidation(
        local_account,
        [crate::StateInvalidationScope::DmHistoryShare {
            peer_account_id: peer_account,
        }],
    );
}

#[derive(Debug, thiserror::Error)]
pub enum DmHistoryShareError {
    #[error("DM history share needs an accepted, unblocked contact")]
    NotFriend,
    #[error("a DM history request to this contact is already pending")]
    Pending,
    #[error("this DM history request is no longer pending or approved")]
    Gone,
    #[error("DM history share range is longer than 3650 days")]
    InvalidDays,
    #[error("DM history share request is invalid")]
    InvalidRequest,
    #[error("DM history share entropy is unavailable")]
    Entropy,
    #[error(transparent)]
    Shape(#[from] DmHistoryShareShapeError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    Archive(#[from] hub_store::MessageArchiveStoreError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Authority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    PeerGovernance(#[from] hub_store::PeerGovernanceStoreError),
    #[error(transparent)]
    Relationship(#[from] hub_store::RelationshipStoreError),
    #[error(transparent)]
    Authoring(#[from] crate::friend_packet_authoring::FriendPacketAuthoringError),
}
