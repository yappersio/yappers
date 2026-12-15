//! Live R is local counted evidence until latest authority and document admission.
//! Durable staging permits empty EOF only; no ticket/consent/receipt is installed.
use super::*;
use hub_core::{
    bounded::BoundedBytes,
    ids::RelationshipEventId,
    mailbox::{request::RequestPlain, storage_types::client_ticket::ClientControlSemanticRow},
    relationship_publication::derive_relationship_mailbox_request_id,
};
use hub_crypto::DeviceKeyBundle;
pub(super) mod continuation;
mod page;
mod retention;
mod verify;
pub use page::LiveRequestPage;
pub use verify::PreparedLiveControl;
#[cfg(test)]
mod tests;

/// Closed pre-writer authorship and exact local-device binding for live staging.
pub struct PreparedLiveRequest {
    local: crate::mailbox::inbox_state::local::LocalReceiveWitness,
    row: ClientControlSemanticRow,
    node: RelationshipEventId,
    now_ms: u64,
}

/// Transport-only staging outcomes grant no delivery or contact consent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveRequestStage {
    /// Exact R is durably retained locally for foreground authority processing.
    Staged,
    /// The same node/evidence was already retained; no second effect was created.
    Duplicate,
    /// Private policy, block or finite intake capacity refused storage; EOF remains identical.
    Refused,
}

/// Whether `prepared` is a request already held: its exact node, its exact control row (a
/// different row under the same key is refused), or the same logical request in verified
/// mailbox evidence.
fn is_duplicate(
    tx: &redb::WriteTransaction,
    prepared: &PreparedLiveRequest,
) -> MailboxResult<bool> {
    if crate::relationship::request_nodes::rows::contains_exact(
        tx,
        prepared.row.account,
        prepared.row.peer,
        prepared.node,
        prepared.row.body.as_slice(),
    )? {
        return Ok(true);
    }
    let key = key(prepared.row.account, prepared.node);
    let old = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(key.as_slice())?
        .map(|v| v.value().to_vec());
    if let Some(old) = old {
        let old = decode_canonical_body::<ClientControlSemanticRow>(&old)?;
        same(&old, &prepared.row)?;
        return Ok(true);
    }
    // Already verified mailbox evidence also owns this exact logical request.
    let semantic_key = super::semantic::key(&prepared.row);
    if let Some(old) = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(semantic_key.as_slice())?
    {
        let old = decode_canonical_body::<ClientControlSemanticRow>(old.value())?;
        if same(&old, &prepared.row).is_ok() {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn prefix(account: AccountId) -> Vec<u8> {
    [b"live-request/".as_slice(), account.as_bytes()].concat()
}
pub(super) fn key(account: AccountId, node: RelationshipEventId) -> Vec<u8> {
    [prefix(account).as_slice(), node.as_bytes()].concat()
}
fn same(old: &ClientControlSemanticRow, new: &ClientControlSemanticRow) -> MailboxResult<()> {
    if old.account != new.account
        || old.peer != new.peer
        || old.kind != new.kind
        || old.logical != new.logical
        || old.body != new.body
        || old.identity != new.identity
        || old.not_after != new.not_after
    {
        return Err(MailboxError::ImmutableConflict);
    }
    Ok(())
}

impl MailboxRepository<'_> {
    /// Point-reads exact local live evidence without granting membership or consent.
    pub fn live_request_event(
        &self,
        account: AccountId,
        node: RelationshipEventId,
    ) -> MailboxResult<Option<ClientControlSemanticRow>> {
        let read = self.store.database().begin_read()?;
        let row = read
            .open_table(schema::MAILBOX_CONTROL)?
            .get(key(account, node).as_slice())?
            .map(|value| decode_canonical_body::<ClientControlSemanticRow>(value.value()))
            .transpose()?;
        if let Some(event) = &row {
            let request = decode_canonical_body::<RequestPlain>(event.body.as_slice())?;
            if event.account != account
                || request.recipient != account
                || request.sender != event.peer
                || event.kind != ClientControlKind::REQUEST
                || request.request_id != event.logical
                || event.identity != control_identity(event.kind, event.body.as_slice())
                || derive_relationship_mailbox_request_id(&request)? != node
            {
                return Err(MailboxError::Integrity("live request row identity"));
            }
        }
        Ok(row)
    }

    /// Checks root-certified R authorship and current local device before expensive
    /// policy/work checks. Current sender membership is deliberately not inferred.
    pub fn prepare_live_request(
        &self,
        account: AccountId,
        device: &DeviceKeyBundle,
        request: &RequestPlain,
        now_ms: u64,
    ) -> MailboxResult<PreparedLiveRequest> {
        let local = self.local_receive_witness(account, device)?;
        hub_crypto::mailbox::verify_live_request_signature(request, account)?;
        let not_after = request
            .created_at
            .checked_add(hub_crypto::mailbox::REQUEST_LIFETIME_MS)
            .ok_or(MailboxError::InvalidInput("live request deadline"))?;
        if now_ms >= not_after
            || request.created_at > now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
        {
            return Err(MailboxError::InvalidInput("live request clock or expiry"));
        }
        let bytes = encode_canonical_body(request)?;
        let identity = control_identity(ClientControlKind::REQUEST, &bytes);
        let node = derive_relationship_mailbox_request_id(request)?;
        let row = ClientControlSemanticRow {
            account,
            peer: request.sender,
            kind: ClientControlKind::REQUEST,
            logical: request.request_id,
            body: BoundedBytes::new(bytes)
                .map_err(|_| MailboxError::InvalidInput("live request size"))?,
            identity,
            not_after,
            handled: false,
            ext: Default::default(),
        };
        Ok(PreparedLiveRequest {
            local,
            row,
            node,
            now_ms,
        })
    }

    /// 0.0.3 review A8: whether `prepared` is a request already held here, so a replayed
    /// copy is answered as a duplicate before it spends its sender's intake quota. Nothing is
    /// written.
    pub fn live_request_is_duplicate(&self, prepared: &PreparedLiveRequest) -> MailboxResult<bool> {
        let database = self.store.database();
        let tx = crate::durable_write(&database)?;
        let duplicate = is_duplicate(&tx, prepared)?;
        // Nothing was written: dropping the transaction aborts it.
        drop(tx);
        Ok(duplicate)
    }

    /// Commits admitted exact R before transport EOF. Private policy, block and
    /// intake-cap refusals retain no new row and convey the same empty completion.
    /// No row here is serialized into DeviceSync or interpreted as ContactView.
    pub fn stage_live_request(
        &self,
        prepared: PreparedLiveRequest,
        admit: bool,
    ) -> MailboxResult<LiveRequestStage> {
        let database = self.store.database();
        let tx = crate::durable_write(&database)?;
        prepared
            .local
            .check(self.store, database.generation(), &tx)?;
        if is_duplicate(&tx, &prepared)? {
            return Ok(LiveRequestStage::Duplicate);
        }
        let blocked = crate::account_blocks::is_blocked_in_write(
            &tx,
            prepared.row.account,
            prepared.row.peer,
        )?;
        if !admit || blocked {
            return Ok(LiveRequestStage::Refused);
        }
        if !retention::make_room(&tx, &prepared.row, prepared.now_ms)? {
            tx.commit()?;
            return Ok(LiveRequestStage::Refused);
        }
        let key = key(prepared.row.account, prepared.node);
        crate::mailbox::control::persistence::put(
            &tx,
            schema::MAILBOX_CONTROL,
            &key,
            &encode_canonical_body(&prepared.row)?,
        )?;
        tx.commit()?;
        Ok(LiveRequestStage::Staged)
    }

    /// Marks only this exact local live event consumed, after document commit or
    /// explicit rejection. The document-admission transaction uses the same helper.
    pub fn mark_live_request_handled(&self, event: &ClientControlSemanticRow) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        mark_handled_in_write(&tx, event)?;
        tx.commit()?;
        Ok(())
    }
}

pub(in crate::mailbox) fn mark_handled_in_write(
    tx: &redb::WriteTransaction,
    event: &ClientControlSemanticRow,
) -> MailboxResult<()> {
    let request = decode_canonical_body::<RequestPlain>(event.body.as_slice())?;
    let node = derive_relationship_mailbox_request_id(&request)?;
    let key = key(event.account, node);
    let mut row = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(key.as_slice())?
        .map(|v| decode_canonical_body::<ClientControlSemanticRow>(v.value()))
        .transpose()?
        .ok_or(MailboxError::NotFound)?;
    same(&row, event)?;
    row.handled = true;
    row.ext.rejected = None;
    row.ext.deferred_inputs = None;
    continuation::remove_in_write(tx, event)?;
    crate::mailbox::control::persistence::put(
        tx,
        schema::MAILBOX_CONTROL,
        &key,
        &encode_canonical_body(&row)?,
    )
}

pub(super) fn absorb_in_write(
    tx: &redb::WriteTransaction,
    event: &ClientControlSemanticRow,
) -> MailboxResult<()> {
    if event.kind != ClientControlKind::REQUEST {
        return Ok(());
    }
    continuation::remove_in_write(tx, event)?;
    let request = decode_canonical_body::<RequestPlain>(event.body.as_slice())?;
    let node = derive_relationship_mailbox_request_id(&request)?;
    let key = key(event.account, node);
    let old = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(key.as_slice())?
        .map(|v| v.value().to_vec());
    if let Some(old) = old {
        same(
            &decode_canonical_body::<ClientControlSemanticRow>(&old)?,
            event,
        )?;
        // The mailbox's own admission policy is checked independently. A live
        // work/policy refusal cannot poison an otherwise valid mailbox request.
        crate::mailbox::control::persistence::remove(tx, schema::MAILBOX_CONTROL, &key)?;
    }
    Ok(())
}
