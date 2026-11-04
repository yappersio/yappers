//! Restartable encrypted record staging; rows never establish publisher authority by themselves.

use crate::mailbox::{ids::StoreId, mailbox_body, records::RecordHead};
use crate::{
    bounded::BoundedBytes,
    codec::{CanonicalBytes, CanonicalShapeError},
    ids::AccountId,
};
crate::wire::open_u16_registry!(
    /// Local recovery/authority acquisition state; unknown states remain read-only.
    RecordDownloadState { DOWNLOADING=0, COMPLETE=1, INSTALLED=2, UNSUPPORTED=3, DISCARDING=4 }
);
impl crate::codec::ValidateField for RecordDownloadState {}
impl crate::mailbox::limits::WireMaximum for RecordDownloadState {
    const MAX: usize = 3;
}
crate::wire::open_u16_registry!(
    /// Exact local record publication readiness; no network page is exposed while preparing.
    ClientPublicationState { PREPARING=0, READY=1, PUBLISHED=2, UNSUPPORTED=3, ADOPTED=4, DEAD=5 }
);
impl crate::codec::ValidateField for ClientPublicationState {}
impl crate::mailbox::limits::WireMaximum for ClientPublicationState {
    const MAX: usize = 3;
}
mailbox_body! {
    /// Normalized local ownership evidence captured before sealing, checked again before each outgoing page.
    ClientPublicationOwner,max=335,ext=64,{
        /// Owning account.
        account:AccountId,
        /// Originally selected service.
        store:StoreId,
        /// Current local publishing device.
        device:crate::ids::DeviceId,
        /// Current local device generation.
        generation:u32,
        /// Active selected root-roster slot.
        slot:crate::mailbox::ids::SlotId,
        /// Complete current local identity marker commitment.
        identity:[u8;32],
        /// Exact current own authority fingerprint.
        authority:[u8;32],
        /// Current own target manifest identity.
        manifest_id:[u8;32],
        /// Family-specific owner commitment: authority derivation/access/read policy or complete recovery owner image.
        control:[u8;32],
        /// Exact selected signed root roster commitment.
        roster:[u8;32],
        /// Recovery control-change witness; authority uses zero so unrelated tickets do not create snapshots.
        control_revision:u64,
    }
}
crate::codec::extensions! {
    /// Local resolution metadata; immutable heads and ciphertext never change.
    pub struct PublicationExtensions {
        /// Logical revision from the completely validated signed authority start.
        1 => snapshot_revision: u64,
        /// Replacement candidate, recorded only after conclusive owner-selector evidence.
        4 => replaced_by: [u8; 16],
        /// Original authority page key, retained across root-bound access renewal.
        6 => seal_key: [u8; 32],
    }
}
mailbox_body! {
    /// Durable immutable publication identity and retry progress, separate from raw record acquisition.
    ClientPublicationRow,max=809,ext=64,ext_type=PublicationExtensions,{
        /// Local publishing account.
        account:AccountId,
        /// Originally selected service namespace.
        store:StoreId,
        /// Local staging identity holding every exact encrypted page.
        job:[u8;16],
        /// Signed immutable record commitment, including original record_id and CAS predecessor.
        head:CanonicalBytes<RecordHead,296>,
        /// Recovery's frozen32-byte page seed; authority uses its retained fresh-nonce pages instead.
        recovery_seed:Option<[u8;32]>,
        /// Preparing, ready, fully acknowledged or retained unsupported publication.
        state:ClientPublicationState,
        /// First page without an acknowledged response; prior pages can be retransmitted identically.
        next_page:u32,
        /// Original requested superseded-authority retirement day, never silently shortened on retry.
        retire_previous_day:u32,
        /// Closed local lifecycle/current-authority/control binding captured before preparation.
        owner:CanonicalBytes<ClientPublicationOwner,335>,
    };validate=validate_publication_row
}
crate::codec::extensions! {
    /// Local release accounting; never authority or publication freshness evidence.
    pub struct PublicationReferenceExtensions {
        /// Frozen outbox Inners naming this exact record.
        2 => pins: u32,
        /// Prior root-roster key for a local removed-publisher obligation.
        4 => removed_slot_key: [u8; 32],
    }
}
mailbox_body! {
    /// Local index into immutable publication rows; never sent to a store or peer.
    ClientPublicationReference,max=80,ext=64,ext_type=PublicationReferenceExtensions,{
        /// Exact retained publication staging identity.
        job:[u8;16],
    }
}
crate::codec::extensions! {
    /// Local consumer ownership of encrypted acquisition staging; never sent on the wire.
    pub struct RestoreJobExtensions {
        /// Durable unresolved controls still naming this exact job.
        2 => references: u32,
    }
}
mailbox_body! {
    /// Exact immutable candidate head and monotonic acquisition progress.
    ClientRestoreJob,max=502,ext=64,ext_type=RestoreJobExtensions,{
        /// Local account staging the record.
        account:AccountId,
        /// Account whose authority or recovery state is expected.
        peer:AccountId,
        /// Pinned source service identity.
        store:StoreId,
        /// Fresh local acquisition identity.
        job:[u8;16],
        /// Exact signed commitment returned by the authenticated service path.
        head:CanonicalBytes<RecordHead,296>,
        /// First not-yet-durably-staged encrypted page.
        next_page:u32,
        /// Exact encrypted bytes staged so far.
        received_bytes:u64,
        /// Download, complete, installed or retained unsupported state.
        state:RecordDownloadState,
        /// Corrected last progress time; no signature ordering uses it.
        updated_at_ms:u64,
        /// Local CAS revision of this job.
        revision:u64,
        /// Last house format level used for interpretation.
        format_level:u32,
        /// Whether the acquisition started with a latest (record_id=None) lookup.
        latest:bool,
    };validate=validate_restore_job
}
mailbox_body! {
    /// Exact recovered contact evidence; installation alone does not accept a friendship.
    ClientRecoveryContactRow,max=818,ext=64,{
        /// Local recovering account.
        account:AccountId,
        /// Contact identity projected only for bounded indexing.
        peer:AccountId,
        /// Exact independently signed-parent contact summary, including future child extensions.
        summary:CanonicalBytes<crate::mailbox::records::RecoveryContactSummary,688>,
    }
}
mailbox_body! {
    /// Retired contact evidence remains separate from active summaries and cannot be overwritten by them.
    ClientRecoveryRetiredRow,max=233,ext=64,{
        /// Local recovering account.
        account:AccountId,
        /// Retired contact identity projected only for bounded indexing.
        peer:AccountId,
        /// Exact retained decision; opaque future semantics grant no friendship.
        decision:CanonicalBytes<crate::mailbox::records::RetiredContact,104>,
    }
}
mailbox_body! {
    /// Authenticated account-source ticket evidence awaiting complete latest peer authority.
    ClientRecoveredTicketRow,max=2681,ext=64,{
        /// Local recovering/synchronizing account.
        account:AccountId,
        /// Issuer account, indexed independently of any publisher timestamp.
        peer:AccountId,
        /// Exact original received capability and authority access.
        received:CanonicalBytes<crate::mailbox::sync_types::ReceivedTicket,2551>,
    }
}
mailbox_body! {
    /// Exact encrypted page, retained on Unknown and never silently rewritten.
    ClientRestorePage,max=262120,ext=64,{
        /// Local staging account.
        account:AccountId,
        /// Acquisition identity matching its job.
        job:[u8;16],
        /// Exact zero-based encrypted page position.
        index:u32,
        /// Encrypted page bytes including its existing nonce/encapsulation and tag.
        bytes:BoundedBytes<262000>,
    }
}
fn validate_publication_row(
    row: &ClientPublicationRow,
) -> Result<(), crate::codec::CanonicalShapeError> {
    if !row.state.is_known() {
        return Err(CanonicalShapeError::unknown(row.state.code()));
    }
    if row
        .ext
        .snapshot_revision
        .is_some_and(|revision| revision == 0 || revision > u64::from(u32::MAX))
        || row.ext.snapshot_revision.is_some() != row.ext.seal_key.is_some()
    {
        return Err(CanonicalShapeError::new("publication snapshot metadata"));
    }
    let head = row.head.decode().map_err(crate::codec::child_error)?;
    if head.kind != crate::mailbox::records::RecordKind::ACCOUNT_AUTHORITY
        && (row.ext.snapshot_revision.is_some() || row.state == ClientPublicationState::ADOPTED)
    {
        return Err(CanonicalShapeError::new(
            "authority-only publication metadata",
        ));
    }
    let owner = row.owner.decode().map_err(crate::codec::child_error)?;
    if owner.account != row.account
        || owner.store != row.store
        || (head.kind != crate::mailbox::records::RecordKind::ACCOUNT_AUTHORITY
            && owner.slot != head.publisher_slot)
    {
        return Err(CanonicalShapeError::new("publication owner scope"));
    }
    if row.next_page > head.page_count
        || (head.kind == crate::mailbox::records::RecordKind::RECOVERY)
            != row.recovery_seed.is_some()
    {
        return Err(CanonicalShapeError::new(
            "publication progress or seed family",
        ));
    }
    Ok(())
}

fn validate_restore_job(row: &ClientRestoreJob) -> Result<(), crate::codec::CanonicalShapeError> {
    if !row.state.is_known() {
        return Err(CanonicalShapeError::unknown(row.state.code()));
    }
    let head = row.head.decode().map_err(crate::codec::child_error)?;
    if row.next_page > head.page_count || row.received_bytes > u64::from(head.total_bytes) {
        return Err(CanonicalShapeError::new(
            "record staging progress exceeds head",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::codec::CanonicalBody;
    #[test]
    fn complete_resolution_metadata_and_future_even_field_fit_e64() {
        let mut ext = PublicationExtensions {
            snapshot_revision: Some(u64::from(u32::MAX)),
            replaced_by: Some([2; 16]),
            seal_key: Some([3; 32]),
            unknown: Default::default(),
        };
        ext.unknown.push(2, vec![9]);
        let bytes = postcard::to_allocvec(&ext).unwrap();
        assert!(bytes.len() <= ClientPublicationRow::MAX_EXTENSION_BYTES);
        let decoded: PublicationExtensions = postcard::from_bytes(&bytes).unwrap();
        assert!(decoded == ext);
    }
    #[test]
    fn structural_maxima_include_complete_e64() {
        assert_eq!(
            ClientPublicationReference::STRUCTURAL_MAX_BYTES,
            ClientPublicationReference::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientPublicationRow::STRUCTURAL_MAX_BYTES,
            ClientPublicationRow::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientPublicationOwner::STRUCTURAL_MAX_BYTES,
            ClientPublicationOwner::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientRestoreJob::STRUCTURAL_MAX_BYTES,
            ClientRestoreJob::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientRecoveryContactRow::STRUCTURAL_MAX_BYTES,
            ClientRecoveryContactRow::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientRecoveryRetiredRow::STRUCTURAL_MAX_BYTES,
            ClientRecoveryRetiredRow::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientRecoveredTicketRow::STRUCTURAL_MAX_BYTES,
            ClientRecoveredTicketRow::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientRestorePage::STRUCTURAL_MAX_BYTES,
            ClientRestorePage::MAX_BODY_BYTES
        );
    }
}

#[cfg(test)]
mod forward_tests;
