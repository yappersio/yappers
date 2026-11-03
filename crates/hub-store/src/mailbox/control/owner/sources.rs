//! Compact original root bindings survive independent epoch convergence without reconstructing signatures.
use super::*;
use hub_core::mailbox::storage_types::client_control::ClientDiscoverySourceRow;
fn key(account: AccountId, authority: bool, epoch: u32) -> Vec<u8> {
    [
        if authority {
            b"authority-source/".as_slice()
        } else {
            b"request-source/".as_slice()
        },
        account.as_bytes(),
        &epoch.to_be_bytes(),
    ]
    .concat()
}
pub(super) fn retain(
    tx: &redb::WriteTransaction,
    prepared: &PreparedControlImage,
) -> MailboxResult<()> {
    let state = &prepared.state;
    let incoming = ClientDiscoverySourceRow {
        account: state.account,
        authority_epoch: state.authority_epoch,
        request_epoch: state.request_epoch,
        authority_mrs: prepared.authority_mrs,
        request_mrs: prepared.request_mrs,
        authority: state.own_authority.clone(),
        bootstrap: state.root_bootstrap.clone(),
        ext: hub_core::mailbox::sync_types::AuthorityKeyGeneration {
            key_epoch: state.ext.key_epoch,
            ..Default::default()
        },
    };
    for (is_authority, epoch) in [(true, state.authority_epoch), (false, state.request_epoch)] {
        let key = key(state.account, is_authority, epoch);
        let old = tx
            .open_table(schema::MAILBOX_CONTROL)?
            .get(key.as_slice())?
            .map(|v| decode_canonical_body::<ClientDiscoverySourceRow>(v.value()))
            .transpose()?;
        let mut row = incoming.clone();
        if let Some(old) = old {
            if old.account != state.account {
                return Err(MailboxError::Integrity("discovery source identity"));
            }
            if is_authority {
                if old.authority_epoch != epoch
                    || old.ext.key_epoch(old.authority_epoch)
                        != incoming.ext.key_epoch(incoming.authority_epoch)
                    || old.authority_mrs != incoming.authority_mrs
                    || components::access_hash(&old.authority.decode()?)?
                        != components::access_hash(&incoming.authority.decode()?)?
                {
                    return Err(MailboxError::Conflict);
                }
                continue;
            }
            if old.request_epoch != epoch
                || old.request_mrs != incoming.request_mrs
                || components::request_identity(&old.bootstrap.decode()?)?
                    != components::request_identity(&incoming.bootstrap.decode()?)?
            {
                return Err(MailboxError::Conflict);
            }
            if old.authority_epoch >= incoming.authority_epoch {
                continue;
            }
            row.ext.unknown = old.ext.unknown;
        }
        persistence::put(
            tx,
            schema::MAILBOX_CONTROL,
            &key,
            &encode_canonical_body(&row)?,
        )?;
    }
    Ok(())
}
impl MailboxRepository<'_> {
    /// Returns one/two original coherent sources for exporting the highest independent components.
    /// Each keeps its own root bootstrap and derivation source; callers send complete separate states.
    pub fn current_discovery_sources(
        &self,
        account: AccountId,
    ) -> MailboxResult<Vec<ClientDiscoverySourceRow>> {
        let current = self
            .current_control_image(account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let database = self.store.database();
        if database.generation() != current.database_generation() {
            return Err(MailboxError::StateChanged);
        }
        let read = database.begin_read()?;
        let table = read.open_table(schema::MAILBOX_CONTROL)?;
        if table
            .get(owner_key(account).as_slice())?
            .map(|v| *blake3::hash(v.value()).as_bytes())
            != Some(current.fingerprint())
        {
            return Err(MailboxError::StateChanged);
        }
        let mut sources = Vec::new();
        for (is_authority, epoch) in [
            (true, current.row().authority_epoch),
            (false, current.row().request_epoch),
        ] {
            let row = table
                .get(key(account, is_authority, epoch).as_slice())?
                .map(|v| decode_canonical_body::<ClientDiscoverySourceRow>(v.value()))
                .transpose()?
                .ok_or(MailboxError::Integrity("missing discovery source"))?;
            if row.account != account
                || (if is_authority {
                    row.authority_epoch
                } else {
                    row.request_epoch
                }) != epoch
            {
                return Err(MailboxError::Integrity("discovery source key"));
            }
            if !sources.iter().any(|prior: &ClientDiscoverySourceRow| {
                prior.authority == row.authority && prior.bootstrap == row.bootstrap
            }) {
                sources.push(row);
            }
        }
        Ok(sources)
    }
}
