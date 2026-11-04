//! Explicitly imported discovery is a disposable request-composition cache.
//! It grants no membership/consent and is reverified before any request freeze.
use super::*;
use hub_core::{mailbox::request::FriendDiscovery, wire::Ed25519PublicKey};

fn key(local: AccountId, peer: AccountId) -> Vec<u8> {
    [
        b"request-discovery/".as_slice(),
        local.as_bytes(),
        peer.as_bytes(),
    ]
    .concat()
}

impl MailboxRepository<'_> {
    /// Retains the exact discovery explicitly imported by the user after root
    /// bootstrap/read-access and configured service-pin verification. Replacement
    /// selects that exact artifact; this cache makes no freshness assertion.
    pub fn cache_request_discovery(
        &self,
        local: AccountId,
        exact: &CanonicalBytes<FriendDiscovery, 2302>,
        pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
    ) -> MailboxResult<()> {
        let discovery = exact.decode()?;
        if discovery.account_id == local || local.as_bytes() == &[0; 32] {
            return Err(MailboxError::InvalidInput(
                "request discovery account scope",
            ));
        }
        if let Some(card) = &discovery.ext.direct_card {
            let card = decode_canonical_body::<hub_core::hub_card::HubCard>(card.as_slice())?;
            let manifest = self
                .store
                .manifests()
                .get_trusted(discovery.account_id, card.unsigned.manifest_id)
                .map_err(|_| MailboxError::PendingAuthority)?
                .ok_or(MailboxError::PendingAuthority)?;
            hub_crypto::verify_hub_card(&card, &manifest)?;
        } else {
            hub_crypto::mailbox::verify_bootstrap_access(
                discovery.account_id,
                &discovery.mailbox()?.bootstrap.decode()?,
                &discovery.mailbox()?.authority.decode()?,
                pins,
            )?;
        }
        let tx = crate::durable_write(&self.store.database())?;
        crate::mailbox::control::persistence::put(
            &tx,
            schema::MAILBOX_CONTROL,
            &key(local, discovery.account_id),
            exact.as_bytes(),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Loads bounded advisory discovery for this exact peer. A current card is
    /// never interpreted as a request capability. Callers reverify pins/root
    /// bindings in prepare_request_intent before freezing or transmitting R.
    pub fn request_discovery(
        &self,
        local: AccountId,
        peer: AccountId,
    ) -> MailboxResult<Option<CanonicalBytes<FriendDiscovery, 2302>>> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MAILBOX_CONTROL)?;
        let Some(value) = table.get(key(local, peer).as_slice())? else {
            return Ok(None);
        };
        if value.value().len() > 2302 {
            return Err(MailboxError::Integrity("cached request discovery bound"));
        }
        let exact = CanonicalBytes::<FriendDiscovery, 2302>::from_bytes_preserving_unknown(
            value.value().to_vec(),
        )?;
        if exact.decode()?.account_id != peer || local == peer {
            return Err(MailboxError::Integrity("cached request discovery account"));
        }
        Ok(Some(exact))
    }
}

#[cfg(test)]
mod tests;
