//! First-contact/ticket signatures are verified against the installed latest authority union.

use super::*;
mod acceptance;
pub use acceptance::{PreparedRequestAcceptance, RequestAcceptance};
pub(crate) use acceptance::{apply_request_acceptance_in_write, check_request_acceptance_in_write};

struct TicketSource<'a> {
    latest: &'a ValidatedMailboxAuthority,
    candidate: Option<&'a control::PreparedAuthority>,
    reaccept: bool,
}
impl<'a> TicketSource<'a> {
    fn current(latest: &'a ValidatedMailboxAuthority) -> Self {
        Self {
            latest,
            candidate: None,
            reaccept: false,
        }
    }
    fn candidate(candidate: &'a control::PreparedAuthority) -> Self {
        Self {
            latest: candidate.authority(),
            candidate: Some(candidate),
            reaccept: false,
        }
    }
}

/// A validated capability bound to current local ticket and authority CAS snapshots.
pub struct PreparedTicket {
    account: AccountId,
    peer: AccountId,
    generation: u64,
    expected: Option<[u8; 32]>,
    authority: [u8; 32],
    row: ClientTicketRow,
}
impl MailboxRepository<'_> {
    /// Existing authority refresh can acquire a missing peer ticket after local publication.
    /// Retirement remains authoritative: a retained retired ticket is not missing.
    pub fn needs_ticket_refresh(&self, account: AccountId, peer: AccountId) -> MailboxResult<bool> {
        Ok(self.discovery_publication_confirmed(account)?
            && self.load_ticket(account, peer)?.is_none())
    }
    /// Activates an exact restored/synchronized ticket only after complete latest peer authority was installed.
    /// ReceivedTicket has no certificate; its current active issuer key is established by that governance.
    pub fn prepare_recovered_ticket(
        &self,
        account: AccountId,
        received: &hub_core::mailbox::sync_types::ReceivedTicket,
        latest: &ValidatedMailboxAuthority,
        pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
    ) -> MailboxResult<PreparedTicket> {
        if latest.account() != received.peer {
            return Err(MailboxError::InvalidInput("recovered ticket source"));
        }
        hub_crypto::mailbox::verify_received_ticket_for_current_manifest(
            account,
            received,
            latest
                .manifest()
                .map_err(|_| MailboxError::PendingAuthority)?,
            pins,
        )?;
        self.prepare_checked_ticket(
            account,
            received.ticket.clone(),
            received.authority.clone(),
            None,
            received.ext.bootstrap.clone(),
            TicketSource::current(latest),
        )
    }
    /// Prepares a latest-mode exchange only after its complete authority was installed/unioned.
    pub fn prepare_ticket_exchange(
        &self,
        account: AccountId,
        exchange: &TicketExchange,
        latest: &ValidatedMailboxAuthority,
        pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
    ) -> MailboxResult<PreparedTicket> {
        if latest.account() != exchange.sender {
            return Err(MailboxError::InvalidInput("ticket account"));
        }
        hub_crypto::mailbox::verify_exchange_for_current_manifest(
            exchange,
            account,
            latest
                .manifest()
                .map_err(|_| MailboxError::PendingAuthority)?,
            pins,
        )?;
        self.prepare_checked_ticket(
            account,
            exchange.ticket.clone(),
            exchange.authority.clone(),
            Some(exchange.certificate.clone()),
            exchange.ext.bootstrap.clone(),
            TicketSource::current(latest),
        )
    }
    /// Installs the exact reply ticket from a fully validated current-authority request.
    pub fn prepare_request_ticket(
        &self,
        account: AccountId,
        request: &hub_core::mailbox::request::RequestPlain,
        latest: &ValidatedMailboxAuthority,
        now_ms: u64,
        pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
    ) -> MailboxResult<PreparedTicket> {
        if latest.account() != request.sender
            || request.created_at > now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
            || request
                .created_at
                .checked_add(hub_crypto::mailbox::REQUEST_LIFETIME_MS)
                .is_none_or(|deadline| now_ms >= deadline)
        {
            return Err(MailboxError::InvalidInput("request account or lifetime"));
        }
        hub_crypto::mailbox::verify_request_for_current_manifest(
            request,
            account,
            latest
                .manifest()
                .map_err(|_| MailboxError::PendingAuthority)?,
            pins,
        )?;
        self.prepare_checked_ticket(
            account,
            request.mailbox()?.reply_ticket.clone(),
            request.mailbox()?.authority.clone(),
            Some(request.mailbox()?.certificate.clone()),
            Some(request.mailbox()?.sender_bootstrap.clone()),
            TicketSource::current(latest),
        )
    }
    fn prepare_checked_ticket(
        &self,
        account: AccountId,
        ticket: CanonicalBytes<hub_core::mailbox::ticket::ContactTicket, 584>,
        authority: CanonicalBytes<AuthorityLocator, 1419>,
        certificate: Option<CanonicalBytes<DeviceCertificate, 262>>,
        bootstrap: Option<CanonicalBytes<hub_core::mailbox::request::RequestBootstrap, 456>>,
        source: TicketSource<'_>,
    ) -> MailboxResult<PreparedTicket> {
        let TicketSource {
            latest,
            candidate,
            reaccept,
        } = source;
        let peer = latest.account();
        let database = self.store.database();
        let generation = database.generation();
        let read = database.begin_read()?;
        let current = read
            .open_table(schema::MAILBOX_AUTHORITIES)?
            .get(control::meta_key(account, peer).as_slice())?
            .map(|v| decode_canonical_body::<ClientAuthorityRow>(v.value()))
            .transpose()?;
        if let Some(current) = &current {
            require_authority(current, account, peer)?;
        }
        if let Some(candidate) = candidate {
            if candidate.local_account() != account
                || candidate.database_generation() != generation
                || candidate.authority().account() != peer
                || current.as_ref().map(|v| v.fingerprint) != candidate.expected_fingerprint()
            {
                return Err(MailboxError::StateChanged);
            }
        } else if current.as_ref().map(|v| v.fingerprint) != Some(latest.fingerprint()) {
            return Err(MailboxError::StateChanged);
        }
        let old = read
            .open_table(schema::MAILBOX_TICKETS)?
            .get(key(account, peer).as_slice())?
            .map(|v| v.value().to_vec());
        let prior = old
            .as_ref()
            .map(|v| decode_canonical_body::<ClientTicketRow>(v))
            .transpose()?;
        if !reaccept
            && prior
                .as_ref()
                .is_some_and(|row| row.state == ClientTicketStatus::REVOKED)
        {
            return Err(MailboxError::InvalidInput(
                "locally retired ticket requires explicit contact reacceptance",
            ));
        }
        if let Some(prior) = &prior {
            nonregressing(&prior.ticket.decode()?, &ticket.decode()?)?;
        }
        let revision = prior.as_ref().map_or(Ok(1), |r| {
            r.revision
                .checked_add(1)
                .ok_or(MailboxError::Integrity("ticket revision"))
        })?;
        let row = ClientTicketRow {
            account,
            peer,
            ticket,
            authority,
            certificate,
            authority_fingerprint: latest.fingerprint(),
            revision,
            state: ClientTicketStatus::CURRENT,
            ext: hub_core::mailbox::request::TicketExchangeExtensions {
                bootstrap,
                unknown: prior.map(|row| row.ext.unknown).unwrap_or_default(),
            },
        };
        Ok(PreparedTicket {
            account,
            peer,
            generation,
            expected: old.map(|v| *blake3::hash(&v).as_bytes()),
            authority: latest.fingerprint(),
            row,
        })
    }
    /// Prepares a control ticket for the exact pending authority union installed in the same write.
    pub(crate) fn prepare_control_ticket(
        &self,
        account: AccountId,
        body: &[u8],
        kind: hub_core::mailbox::storage_types::client_ticket::ClientControlKind,
        candidate: &control::PreparedAuthority,
        now_ms: u64,
        pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
    ) -> MailboxResult<PreparedTicket> {
        use hub_core::mailbox::{
            request::RequestPlain, storage_types::client_ticket::ClientControlKind,
        };
        let latest = candidate.authority();
        let manifest = latest
            .manifest()
            .map_err(|_| MailboxError::PendingAuthority)?;
        if kind == ClientControlKind::REQUEST {
            let request = decode_canonical_body::<RequestPlain>(body)?;
            if latest.account() != request.sender
                || request.created_at
                    > now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
                || request
                    .created_at
                    .checked_add(hub_crypto::mailbox::REQUEST_LIFETIME_MS)
                    .is_none_or(|deadline| now_ms >= deadline)
            {
                return Err(MailboxError::InvalidInput("request lifetime or source"));
            }
            hub_crypto::mailbox::verify_request_for_current_manifest(
                &request, account, manifest, pins,
            )?;
            self.prepare_checked_ticket(
                account,
                request.mailbox()?.reply_ticket.clone(),
                request.mailbox()?.authority.clone(),
                Some(request.mailbox()?.certificate.clone()),
                Some(request.mailbox()?.sender_bootstrap.clone()),
                TicketSource::candidate(candidate),
            )
        } else {
            let exchange = decode_canonical_body::<TicketExchange>(body)?;
            if latest.account() != exchange.sender {
                return Err(MailboxError::InvalidInput("exchange source"));
            }
            hub_crypto::mailbox::verify_exchange_for_current_manifest(
                &exchange, account, manifest, pins,
            )?;
            self.prepare_checked_ticket(
                account,
                exchange.ticket,
                exchange.authority,
                Some(exchange.certificate),
                exchange.ext.bootstrap,
                TicketSource::candidate(candidate),
            )
        }
    }
    /// Commits the reply capability before an offline reply is composed or sent.
    pub fn install_ticket(&self, prepared: PreparedTicket) -> MailboxResult<()> {
        let database = self.store.database();
        if database.generation() != prepared.generation {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&database)?;
        apply_ticket_in_write(&tx, &prepared)?;
        tx.commit()?;
        Ok(())
    }
}
pub(in crate::mailbox) fn apply_ticket_in_write(
    tx: &redb::WriteTransaction,
    prepared: &PreparedTicket,
) -> MailboxResult<()> {
    if crate::account_blocks::is_blocked_in_write(tx, prepared.account, prepared.peer)? {
        return Err(MailboxError::InvalidInput(
            "locally blocked peer cannot install a ticket",
        ));
    }
    control::check_control_authority_in_write(
        tx,
        prepared.account,
        prepared.peer,
        Some(prepared.authority),
    )?;
    let key = key(prepared.account, prepared.peer);
    let previous_bytes = tx
        .open_table(schema::MAILBOX_TICKETS)?
        .get(key.as_slice())?
        .map(|v| v.value().to_vec());
    if previous_bytes.as_ref().map(|v| *blake3::hash(v).as_bytes()) != prepared.expected {
        return Err(MailboxError::StateChanged);
    }
    let previous = previous_bytes
        .as_ref()
        .map(|v| decode_canonical_body::<ClientTicketRow>(v))
        .transpose()?;
    if previous.as_ref().is_none_or(|old| {
        old.ticket != prepared.row.ticket
            || old.authority != prepared.row.authority
            || old.certificate != prepared.row.certificate
            || old.state != prepared.row.state
    }) {
        control::revision::bump(tx, prepared.account)?;
    }
    control::persistence::put(
        tx,
        schema::MAILBOX_TICKETS,
        &key,
        &encode_canonical_body(&prepared.row)?,
    )
}
fn nonregressing(
    old: &hub_core::mailbox::ticket::ContactTicket,
    new: &hub_core::mailbox::ticket::ContactTicket,
) -> MailboxResult<()> {
    if new.ext.provider_revision.unwrap_or(0) < old.ext.provider_revision.unwrap_or(0) {
        return Err(MailboxError::Stale);
    }
    let stores = |ticket: &hub_core::mailbox::ticket::ContactTicket| -> MailboxResult<std::collections::BTreeSet<StoreId>> {
        ticket.stores.as_slice().iter().map(|store| Ok(store.decode()?.store_id)).collect()
    };
    if stores(old)? != stores(new)?
        && new.ext.provider_revision.unwrap_or(0) <= old.ext.provider_revision.unwrap_or(0)
    {
        return Err(MailboxError::Stale);
    }
    for before in old.stores.as_slice() {
        let before = before.decode()?;
        for after in new.stores.as_slice() {
            let after = after.decode()?;
            if before.store_id != after.store_id {
                continue;
            }
            if after.epoch < before.epoch {
                return Err(MailboxError::Stale);
            }
            if after.grant_id == before.grant_id {
                if after.grant_revision < before.grant_revision {
                    return Err(MailboxError::Stale);
                }
                if after.grant_revision == before.grant_revision
                    && encode_canonical_body(&after)? != encode_canonical_body(&before)?
                {
                    return Err(MailboxError::Conflict);
                }
            } else if after.epoch <= before.epoch {
                return Err(MailboxError::Conflict);
            }
        }
    }
    Ok(())
}
