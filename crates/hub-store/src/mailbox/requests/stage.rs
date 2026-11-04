//! Trusted local request/grant keys classify controls before ordinary accepted-contact rules.
use super::*;
use hub_core::{
    bounded::BoundedBytes,
    mailbox::{
        copy::InnerKind,
        request::{RequestPlain, TicketExchange},
    },
};
use hub_crypto::mailbox::{
    MailboxSecret, PersistentDomain, RequestReceiver, SealedOuter, open_outer, verify_certificate,
    verify_persistent,
};
use zeroize::Zeroizing;

struct OpenedControl<'a> {
    kind: ClientControlKind,
    body: &'a [u8],
    peer: AccountId,
    not_after: u64,
}
impl MailboxRepository<'_> {
    /// Selects an exact installed current or retained root-authenticated request epoch.
    pub fn receive_request_key(
        &self,
        account: AccountId,
        store: StoreId,
        entry: GrantId,
        epoch: u32,
    ) -> MailboxResult<Option<RequestReceiver>> {
        use hub_core::mailbox::storage_types::client_control::ClientRequestKeyRow;
        let database = self.store.database();
        let read = database.begin_read()?;
        let key = [
            b"request-key/".as_slice(),
            account.as_bytes(),
            &epoch.to_be_bytes(),
        ]
        .concat();
        let Some(row) = read
            .open_table(schema::MAILBOX_CONTROL)?
            .get(key.as_slice())?
            .map(|v| decode_canonical_body::<ClientRequestKeyRow>(v.value()))
            .transpose()?
        else {
            return Ok(None);
        };
        if row.account != account || row.epoch != epoch {
            return Err(MailboxError::Integrity("request key identity"));
        }
        let bootstrap = row.bootstrap.decode()?;
        if !bootstrap.entries.as_slice().iter().any(|value| {
            value
                .decode()
                .is_ok_and(|value| value.store_id == store && value.entry_id == entry.into_bytes())
        }) {
            return Ok(None);
        }
        let roster = read
            .open_table(schema::MAILBOX_STORE_CONTROL)?
            .get(super::super::control::store_key(account, store).as_slice())?
            .map(|v| {
                decode_canonical_body::<
                    hub_core::mailbox::storage_types::client_control::ClientStoreControlRow,
                >(v.value())
            })
            .transpose()?
            .ok_or(MailboxError::PendingAuthority)?
            .roster
            .decode()?;
        if self.store.database_generation() != database.generation() {
            return Err(MailboxError::StateChanged);
        }
        let secret = MailboxSecret::from_bytes(Zeroizing::new(row.mrs));
        Ok(Some(RequestReceiver::derive(
            &secret,
            store,
            roster.allocation,
            epoch,
            account,
        )?))
    }
    /// Returns true only after an opened signed control is durably staged. No Stored ACK follows yet.
    pub fn try_stage_control(
        &self,
        account: AccountId,
        store: StoreId,
        copy: &CanonicalBytes<Copy, 278762>,
        now_ms: u64,
    ) -> MailboxResult<bool> {
        let outer = copy.decode()?;
        let header = outer.header.decode()?;
        if let Some(receiver) =
            self.receive_request_key(account, store, header.grant_id, header.epoch)?
        {
            if header.not_after <= now_ms {
                return Err(MailboxError::InvalidInput("expired control copy"));
            }
            let exact = receiver.open(&outer)?;
            let request = decode_canonical_body::<RequestPlain>(&exact)?;
            if request.created_at > now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
                || request
                    .created_at
                    .checked_add(hub_crypto::mailbox::REQUEST_LIFETIME_MS)
                    .is_none_or(|deadline| now_ms >= deadline)
            {
                return Err(MailboxError::InvalidInput("request lifetime"));
            }
            if request.recipient != account {
                return Err(MailboxError::InvalidInput("request recipient"));
            }
            let certificate = request.mailbox()?.certificate.decode()?;
            let verified = verify_certificate(request.sender, &certificate)?;
            verify_persistent(
                verified.signing_key(),
                PersistentDomain::Request,
                &[request.sender.as_bytes()],
                &request.unsigned_bytes()?,
                request.signature,
            )?;
            return self
                .stage_control(
                    account,
                    store,
                    copy,
                    OpenedControl {
                        kind: ClientControlKind::REQUEST,
                        body: &exact,
                        peer: request.sender,
                        not_after: header.not_after,
                    },
                    now_ms,
                )
                .map(|_| true);
        }
        if header.grant_id.is_zero() {
            return Ok(false);
        }
        let keys = match self.receive_key_candidates(account, store, header.grant_id, header.epoch)
        {
            Ok(keys) => keys,
            Err(MailboxError::PendingAuthority) => return Ok(false),
            Err(error) => return Err(error),
        };
        for key in keys {
            let inner = match open_outer(
                key.outer_key(),
                store,
                outer.header.as_bytes(),
                &SealedOuter {
                    enc: outer.enc,
                    ciphertext: outer.ciphertext.as_slice().to_vec(),
                },
            ) {
                Ok(inner) => inner,
                Err(_) => continue,
            };
            if inner.kind() != InnerKind::TICKET_EXCHANGE {
                return Ok(false);
            }
            if header.not_after <= now_ms {
                return Err(MailboxError::InvalidInput("expired control copy"));
            }
            let exchange = decode_canonical_body::<TicketExchange>(inner.artifact())?;
            if exchange.sender != key.peer() || exchange.recipient != account {
                return Err(MailboxError::InvalidInput("ticket exchange peer"));
            }
            let source_key = key
                .copy_keys()
                .iter()
                .find(|copy| copy.store() == store && copy.grant() == header.grant_id)
                .ok_or(MailboxError::PendingAuthority)?;
            if hub_crypto::mailbox::copy_id(
                source_key.key(),
                store,
                exchange.logical_id.as_bytes(),
                0,
                InnerKind::TICKET_EXCHANGE.code(),
            )? != header.copy_id
            {
                return Err(MailboxError::ImmutableConflict);
            }
            let certificate = exchange.certificate.decode()?;
            let verified = verify_certificate(exchange.sender, &certificate)?;
            verify_persistent(
                verified.signing_key(),
                PersistentDomain::TicketExchange,
                &[exchange.sender.as_bytes(), exchange.recipient.as_bytes()],
                &exchange.unsigned_bytes()?,
                exchange.signature,
            )?;
            return self
                .stage_control(
                    account,
                    store,
                    copy,
                    OpenedControl {
                        kind: ClientControlKind::TICKET_EXCHANGE,
                        body: inner.artifact(),
                        peer: exchange.sender,
                        not_after: inner.not_after(),
                    },
                    now_ms,
                )
                .map(|_| true);
        }
        Ok(false)
    }
    fn stage_control(
        &self,
        account: AccountId,
        store: StoreId,
        copy: &CanonicalBytes<Copy, 278762>,
        opened: OpenedControl<'_>,
        now_ms: u64,
    ) -> MailboxResult<()> {
        let OpenedControl {
            kind,
            body,
            peer,
            not_after,
        } = opened;
        let id = copy.decode()?.header.decode()?.copy_id;
        let key = control_key(account, store, id);
        let row = ClientControlJob {
            account,
            store,
            copy_id: id,
            copy: copy.clone(),
            kind,
            body: BoundedBytes::new(body.to_vec())
                .map_err(|_| MailboxError::InvalidInput("control body bound"))?,
            peer,
            identity: control_identity(kind, body),
            not_after,
            retry_at_ms: now_ms,
            state: ClientControlState::STAGED,
            format_level: hub_core::FORMAT_LEVEL,
            authority_fingerprint: [0; 32],
            authority_job: None,
            ext: Default::default(),
        };
        let tx = crate::durable_write(&self.store.database())?;
        if let Some(old) = tx
            .open_table(schema::MAILBOX_CONTROL_JOBS)?
            .get(key.as_slice())?
            .map(|v| decode_canonical_body::<ClientControlJob>(v.value()))
            .transpose()?
        {
            if old.copy.as_bytes() != copy.as_bytes() || old.body.as_slice() != body {
                return Err(MailboxError::ImmutableConflict);
            }
            return Ok(());
        }
        let bytes = encode_canonical_body(&row)?;
        match quarantine::charge_control(&tx, &row, key.len(), None, Some(bytes.len())) {
            Ok(()) => {}
            Err(MailboxError::Capacity(_)) => {
                // Root-certified public control authentication already passed;
                // rejecting excess staging claims no acceptance or custody.
                super::super::inbox_state::reject_copy_in_write(&tx, account, store, copy)?;
                tx.commit()?;
                return Ok(());
            }
            Err(error) => return Err(error),
        }
        tx.open_table(schema::MAILBOX_CONTROL_JOBS)?
            .insert(key.as_slice(), bytes.as_slice())?;
        tx.commit()?;
        Ok(())
    }
}
