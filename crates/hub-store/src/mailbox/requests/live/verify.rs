//! A live stage becomes verified local evidence only after complete latest authority.
//! No fake transport header/source, reply-ticket install or contact projection is used.
use super::*;
use crate::mailbox::control::{PreparedAuthority, apply_authority_in_write};
use hub_core::wire::Ed25519PublicKey;
use hub_viewbase::ValidatedMailboxAuthority;

/// Closed latest-authority transition for one exact locally staged live request.
pub struct PreparedLiveControl {
    row: ClientControlSemanticRow,
    node: RelationshipEventId,
    expected: [u8; 32],
    semantic: Option<[u8; 32]>,
    generation: u64,
    authority: PreparedAuthority,
}
impl MailboxRepository<'_> {
    /// Verifies a raw live request against the complete latest accepted sender
    /// union, including bootstrap/read pins and exact reply-ticket signatures.
    /// This prepares no reply capability and no consent/document effect.
    pub fn prepare_live_control(
        &self,
        event: &ClientControlSemanticRow,
        latest: ValidatedMailboxAuthority,
        now_ms: u64,
        pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
    ) -> MailboxResult<PreparedLiveControl> {
        if event.kind != ClientControlKind::REQUEST
            || event.handled
            || latest.account() != event.peer
        {
            return Err(MailboxError::StateChanged);
        }
        let request = decode_canonical_body::<RequestPlain>(event.body.as_slice())?;
        let node = derive_relationship_mailbox_request_id(&request)?;
        let database = self.store.database();
        let generation = database.generation();
        let read = database.begin_read()?;
        let bytes = read
            .open_table(schema::MAILBOX_CONTROL)?
            .get(key(event.account, node).as_slice())?
            .map(|v| v.value().to_vec())
            .ok_or(MailboxError::NotFound)?;
        let row = decode_canonical_body::<ClientControlSemanticRow>(&bytes)?;
        same(&row, event)?;
        if row.handled
            || row.account != request.recipient
            || row.peer != request.sender
            || row.logical != request.request_id
            || row.identity != control_identity(row.kind, row.body.as_slice())
            || request
                .created_at
                .checked_add(hub_crypto::mailbox::REQUEST_LIFETIME_MS)
                != Some(row.not_after)
            || row.not_after <= now_ms
            || request.created_at > now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
        {
            return Err(MailboxError::StateChanged);
        }
        let authority = self.prepare_control_authority(row.account, latest)?;
        hub_crypto::mailbox::verify_request_for_current_manifest(
            &request,
            row.account,
            authority
                .authority()
                .manifest()
                .map_err(|_| MailboxError::PendingAuthority)?,
            pins,
        )?;
        let semantic = super::super::semantic::snapshot_event(self, &row)?;
        if database.generation() != generation || authority.database_generation() != generation {
            return Err(MailboxError::StateChanged);
        }
        Ok(PreparedLiveControl {
            row,
            node,
            expected: *blake3::hash(&bytes).as_bytes(),
            semantic,
            generation,
            authority,
        })
    }

    /// Atomically installs only verified authority/local evidence and removes
    /// its raw live stage. Caller document admission still checks block/caps.
    pub fn commit_live_control(&self, prepared: PreparedLiveControl) -> MailboxResult<()> {
        let database = self.store.database();
        if database.generation() != prepared.generation {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&database)?;
        let old = tx
            .open_table(schema::MAILBOX_CONTROL)?
            .get(key(prepared.row.account, prepared.node).as_slice())?
            .map(|v| v.value().to_vec())
            .ok_or(MailboxError::StateChanged)?;
        if *blake3::hash(&old).as_bytes() != prepared.expected {
            return Err(MailboxError::StateChanged);
        }
        apply_authority_in_write(&tx, &prepared.authority)?;
        super::super::semantic::apply_event(&tx, &prepared.row, prepared.semantic)?;
        // apply_event normally absorbs the raw row; an existing verified event
        // is also a no-op and must retire its duplicate raw stage.
        super::absorb_in_write(&tx, &prepared.row)?;
        tx.commit()?;
        Ok(())
    }
}
