//! Public first-contact attempts freeze their signed body, seed, destinations and deadline before I/O.
use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    mailbox::{
        request::{FriendDiscovery, RequestPlain},
        storage_types::client_request::{
            ClientRequestDestination, ClientRequestIntent, RequestDeliveryState, RequestIntentPhase,
        },
        work::{Admission, AdmissionKind},
    },
    wire::Ed25519PublicKey,
};
use hub_crypto::{
    EntropySource,
    mailbox::{
        request_header, seal_request, verify_bootstrap_access, verify_request_for_current_manifest,
    },
};
mod page;
mod variants;
pub use page::{RequestOutboxCursor, RequestOutboxPage};

/// A complete public request prepared against current own authority and root-verified recipient discovery.
pub struct PreparedRequestIntent {
    row: ClientRequestIntent,
    generation: u64,
    growth: Option<crate::PreparedRelationshipGrowthAdmission>,
}
impl PreparedRequestIntent {
    /// Binds wider relationship growth to the caller's fresh published account
    /// projection. Its account/peer/evidence revision are checked in the writer.
    #[must_use]
    pub fn with_growth_admission(
        mut self,
        growth: crate::PreparedRelationshipGrowthAdmission,
    ) -> Self {
        self.growth = Some(growth);
        self
    }
}
impl MailboxRepository<'_> {
    /// Advances only direct-only retry scheduling; the signed request stays frozen.
    pub fn defer_direct_request(
        &self,
        account: AccountId,
        id: [u8; 16],
        retry_at: u64,
    ) -> MailboxResult<()> {
        let database = self.store.database();
        let tx = crate::durable_write(&database)?;
        let mut row = load_write(&tx, account, id)?.ok_or(MailboxError::NotFound)?;
        if row.ext.bootstrap.is_some() || !row.destinations.is_empty() {
            return Err(MailboxError::InvalidInput("request is not direct-only"));
        }
        row.ext.direct_retry_at_ms = Some(retry_at.min(row.not_after));
        write(&tx, &row)?;
        tx.commit()?;
        Ok(())
    }
    /// Validates a signed logical request and deterministically prepares both selected store copies.
    pub fn prepare_request_intent(
        &self,
        request: RequestPlain,
        recipient: &FriendDiscovery,
        now: u64,
        pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
        entropy: &mut impl EntropySource,
    ) -> MailboxResult<PreparedRequestIntent> {
        let generation = self.store.database_generation();
        let account = request.sender;
        if recipient.account_id != request.recipient
            || request.created_at > now.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
        {
            return Err(MailboxError::InvalidInput("request destination or clock"));
        }
        let own = self
            .load_control_authority(account, account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let manifest = own.manifest().map_err(|_| MailboxError::PendingAuthority)?;
        if request.ext.mailbox.is_some()
            && self.request_intent(account, request.request_id)?.is_none()
            && request.ext.author_manifest_id
                != Some(
                    self.canonical_request_anchor(
                        account,
                        &request.mailbox()?.certificate.decode()?,
                    )?
                    .into_bytes(),
                )
        {
            return Err(MailboxError::InvalidInput(
                "request author anchor is not canonical at creation",
            ));
        }
        verify_request_for_current_manifest(&request, request.recipient, manifest, &pins)?;
        let bootstrap = match (&request.ext.mailbox, &recipient.ext.mailbox) {
            (Some(_), Some(mailbox)) => {
                let bootstrap = mailbox.bootstrap.decode()?;
                verify_bootstrap_access(
                    recipient.account_id,
                    &bootstrap,
                    &mailbox.authority.decode()?,
                    &pins,
                )?;
                Some(bootstrap)
            }
            _ => None,
        };
        if let Some(bytes) = &request.ext.direct_card {
            let card = decode_canonical_body::<hub_core::hub_card::HubCard>(bytes.as_slice())?;
            hub_crypto::verify_hub_card(&card, manifest)?;
            if request.ext.author_manifest_id != Some(card.unsigned.manifest_id.into_bytes()) {
                return Err(MailboxError::InvalidInput("direct request anchor"));
            }
        }
        let mut seed = [0; 32];
        entropy.fill(&mut seed)?;
        let exact = CanonicalBytes::from_value(&request)?;
        let mut destinations = Vec::new();
        let deadline = request
            .created_at
            .checked_add(hub_crypto::mailbox::REQUEST_LIFETIME_MS)
            .filter(|deadline| now < *deadline)
            .ok_or(MailboxError::InvalidInput("request expired"))?;
        for entry in bootstrap
            .iter()
            .flat_map(|bootstrap| bootstrap.entries.as_slice())
        {
            let store = entry.decode()?.store_id;
            let destination = materialize(
                &request,
                bootstrap.as_ref().ok_or(MailboxError::StateChanged)?,
                store,
                &seed,
                now,
            )?;
            let not_after = destination.copy.decode()?.header.decode()?.not_after;
            if now >= not_after {
                return Err(MailboxError::InvalidInput("request expired"));
            }
            if deadline != not_after {
                return Err(MailboxError::Integrity("request deadline"));
            }
            destinations.push(CanonicalBytes::from_value(&destination)?);
        }
        let row = ClientRequestIntent {
            account,
            peer: request.recipient,
            request_id: request.request_id,
            request: exact,
            seed,
            destinations: BoundedVec::new(destinations)
                .map_err(|_| MailboxError::InvalidInput("request destinations"))?,
            not_after: deadline,
            authority_fingerprint: own.fingerprint(),
            phase: RequestIntentPhase::OPEN,
            ext: hub_core::mailbox::storage_types::client_request::RequestIntentExtensions {
                bootstrap,
                ..Default::default()
            },
        };
        if self.store.database_generation() != generation {
            return Err(MailboxError::StateChanged);
        }
        Ok(PreparedRequestIntent {
            row,
            generation,
            growth: None,
        })
    }
    /// Persists all exact retry inputs atomically; a repeated logical preparation keeps its original seed/copies.
    pub fn persist_request_intent(
        &self,
        prepared: PreparedRequestIntent,
    ) -> MailboxResult<ClientRequestIntent> {
        let database = self.store.database();
        if database.generation() != prepared.generation {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&database)?;
        let row = prepared.row;
        let key = key(row.account, row.request_id);
        if let Some(old) = load_write(&tx, row.account, row.request_id)? {
            if old.request != row.request || old.peer != row.peer {
                return Err(MailboxError::ImmutableConflict);
            }
            if !crate::relationship::request_nodes::contains_in_write(
                &tx,
                old.account,
                &old.request.decode()?,
            )? {
                return Err(MailboxError::Integrity(
                    "request intent has no relationship document node",
                ));
            }
            return Ok(old);
        }
        super::super::control::check_control_authority_in_write(
            &tx,
            row.account,
            row.account,
            Some(row.authority_fingerprint),
        )?;
        if let Some(growth) = prepared.growth {
            crate::relationship::request_nodes::publish_admitted_in_write(
                &tx,
                row.account,
                &row.request.decode()?,
                &growth,
            )?;
        } else {
            crate::relationship::request_nodes::publish_in_write(
                &tx,
                row.account,
                &row.request.decode()?,
            )?;
        }
        super::super::control::persistence::put(
            &tx,
            schema::MAILBOX_CONTROL,
            &key,
            &encode_canonical_body(&row)?,
        )?;
        tx.commit()?;
        Ok(row)
    }
    /// Point-reads an exact outgoing public request; callers never reconstruct a missing intent.
    pub fn request_intent(
        &self,
        account: AccountId,
        id: [u8; 16],
    ) -> MailboxResult<Option<ClientRequestIntent>> {
        let read = self.store.database().begin_read()?;
        let row = read
            .open_table(schema::MAILBOX_CONTROL)?
            .get(key(account, id).as_slice())?
            .map(|v| decode_canonical_body::<ClientRequestIntent>(v.value()))
            .transpose()?;
        if row
            .as_ref()
            .is_some_and(|row| row.account != account || row.request_id != id)
        {
            return Err(MailboxError::Integrity("request intent identity"));
        }
        Ok(row)
    }
    /// Replaces only canonical admission evidence, preserving every signed request/copy/deadline byte.
    pub fn set_request_admission(
        &self,
        account: AccountId,
        id: [u8; 16],
        store: StoreId,
        admission: CanonicalBytes<Admission, 421>,
    ) -> MailboxResult<()> {
        admission.decode()?;
        let tx = crate::durable_write(&self.store.database())?;
        let mut row = load_write(&tx, account, id)?.ok_or(MailboxError::NotFound)?;
        let selected = latest_index(&row, store)?;
        let mut destinations = row.destinations.into_inner();
        let exact = destinations
            .get_mut(selected)
            .ok_or(MailboxError::Integrity("request destination"))?;
        let mut destination = exact.decode()?;
        destination.admission = admission;
        *exact = CanonicalBytes::from_value(&destination)?;
        row.destinations = BoundedVec::new(destinations)
            .map_err(|_| MailboxError::Integrity("request destination bound"))?;
        write(&tx, &row)?;
        tx.commit()?;
        Ok(())
    }
    /// Updates only the exact submitted copy. Timeout/backoff never creates a new outer identity.
    pub fn record_request_result(
        &self,
        account: AccountId,
        id: [u8; 16],
        store: StoreId,
        copy_id: CopyId,
        state: RequestDeliveryState,
        next: u64,
    ) -> MailboxResult<()> {
        if !state.is_known() {
            return Err(MailboxError::InvalidInput("request result state"));
        }
        let tx = crate::durable_write(&self.store.database())?;
        let mut row = load_write(&tx, account, id)?.ok_or(MailboxError::NotFound)?;
        let mut destinations = row.destinations.into_inner();
        let mut found = false;
        for exact in &mut destinations {
            let mut destination = exact.decode()?;
            if destination.store == store
                && destination.copy.decode()?.header.decode()?.copy_id == copy_id
            {
                if destination.state != RequestDeliveryState::COMMITTED {
                    destination.state = state;
                    destination.retry_at_ms = next;
                    destination.attempts = destination.attempts.saturating_add(1);
                }
                *exact = CanonicalBytes::from_value(&destination)?;
                found = true;
            }
        }
        if !found {
            return Err(MailboxError::StateChanged);
        }
        row.destinations = BoundedVec::new(destinations)
            .map_err(|_| MailboxError::Integrity("request destination bound"))?;
        let mut stores = std::collections::BTreeMap::new();
        for exact in row.destinations.as_slice() {
            let d = exact.decode()?;
            let committed = stores.entry(d.store).or_insert(false);
            *committed |= d.state == RequestDeliveryState::COMMITTED;
        }
        if row.phase == RequestIntentPhase::OPEN && stores.values().all(|value| *value) {
            row.phase = RequestIntentPhase::COMPLETE;
        }
        write(&tx, &row)?;
        tx.commit()?;
        Ok(())
    }
    /// Explicit local cancellation retains frozen copies and completed custody evidence.
    pub fn cancel_request_intent(&self, account: AccountId, id: [u8; 16]) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        let mut row = load_write(&tx, account, id)?.ok_or(MailboxError::NotFound)?;
        if row.phase == RequestIntentPhase::OPEN {
            row.phase = RequestIntentPhase::CANCELLED;
            write(&tx, &row)?;
        }
        tx.commit()?;
        Ok(())
    }
}
fn materialize(
    request: &RequestPlain,
    bootstrap: &hub_core::mailbox::request::RequestBootstrap,
    store: StoreId,
    seed: &[u8; 32],
    now: u64,
) -> MailboxResult<ClientRequestDestination> {
    let header = request_header(bootstrap, store, request)?;
    let copy = seal_request(
        bootstrap,
        store,
        &encode_canonical_body(&header)?,
        &encode_canonical_body(request)?,
        seed,
    )?;
    Ok(ClientRequestDestination {
        store,
        copy: CanonicalBytes::from_value(&copy)?,
        admission: CanonicalBytes::from_value(&Admission {
            kind: AdmissionKind::INVITATION,
            payload: BoundedBytes::new(bootstrap.invitation_token.to_vec())
                .map_err(|_| MailboxError::InvalidInput("request token"))?,
            ext: Default::default(),
        })?,
        state: RequestDeliveryState::READY,
        retry_at_ms: now,
        attempts: 0,
        ext: Default::default(),
    })
}
fn key(account: AccountId, id: [u8; 16]) -> Vec<u8> {
    [b"request-out/".as_slice(), account.as_bytes(), &id].concat()
}
fn load_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    id: [u8; 16],
) -> MailboxResult<Option<ClientRequestIntent>> {
    let row = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(key(account, id).as_slice())?
        .map(|v| decode_canonical_body::<ClientRequestIntent>(v.value()))
        .transpose()?;
    if row
        .as_ref()
        .is_some_and(|row| row.account != account || row.request_id != id)
    {
        return Err(MailboxError::Integrity("request intent identity"));
    }
    Ok(row)
}
fn write(tx: &redb::WriteTransaction, row: &ClientRequestIntent) -> MailboxResult<()> {
    super::super::control::persistence::put(
        tx,
        schema::MAILBOX_CONTROL,
        &key(row.account, row.request_id),
        &encode_canonical_body(row)?,
    )
}
fn latest_index(row: &ClientRequestIntent, store: StoreId) -> MailboxResult<usize> {
    row.destinations
        .as_slice()
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let d = v.decode()?;
            Ok((i, d.store, d.copy.decode()?.header.decode()?.epoch))
        })
        .collect::<MailboxResult<Vec<_>>>()?
        .into_iter()
        .filter(|(_, s, _)| *s == store)
        .max_by_key(|(_, _, epoch)| *epoch)
        .map(|(i, _, _)| i)
        .ok_or(MailboxError::NotFound)
}
