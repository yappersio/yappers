//! Rebuild private receive indexes from known contacts and already verified grant decisions.
use super::*;

/// Process-local continuation through at most 64 peer/secret pairs per turn.
#[derive(Clone, Copy)]
pub struct ReceiveBindingCursor {
    epoch: u32,
    after: Option<AccountId>,
}

/// One bounded index repair observation; no network work or consent is created.
#[derive(Default)]
pub struct ReceiveBindingRepair {
    /// Continuation after at most 64 peer/secret pairs.
    pub after: Option<ReceiveBindingCursor>,
    /// At least one missing private binding was reconstructed.
    pub changed: bool,
    /// Scoped unusable grant decisions, left unchanged.
    pub issues: usize,
}

impl MailboxRepository<'_> {
    /// Repairs only derived indexes; this issues no grant, ticket or relationship permission.
    pub fn repair_receive_bindings(
        &self,
        account: AccountId,
        after: Option<ReceiveBindingCursor>,
    ) -> MailboxResult<ReceiveBindingRepair> {
        let stores = self.owned_store_headers(account)?.stores;
        let Some(view) = self
            .store
            .account_views()
            .load_current_checkpoint(account)
            .map_err(|error| match error {
                crate::AccountViewCheckpointStoreError::Store(error) => MailboxError::from(error),
                _ => MailboxError::StateChanged,
            })?
        else {
            return Ok(ReceiveBindingRepair::default());
        };
        let peers = view.snapshot.id_body.contacts.as_slice();
        if peers.is_empty() || stores.is_empty() {
            return Ok(ReceiveBindingRepair::default());
        }
        let current = self
            .current_control_image(account)?
            .ok_or(MailboxError::PendingAuthority)?;
        if self.store.database_generation() != current.generation {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&self.store.database())?;
        let mut cursor = after.unwrap_or(ReceiveBindingCursor {
            epoch: current.row.epoch,
            after: None,
        });
        let mut changed = false;
        let mut issues = 0;
        for _ in 0..64 {
            let index = cursor
                .after
                .map_or(0, |peer| peers.partition_point(|c| c.peer_account <= peer));
            if index == peers.len() {
                let Some(epoch) = next_epoch(&tx, account, cursor.epoch, current.row.epoch)? else {
                    tx.commit()?;
                    return Ok(ReceiveBindingRepair {
                        after: None,
                        changed,
                        issues,
                    });
                };
                cursor = ReceiveBindingCursor { epoch, after: None };
            }
            let index = cursor
                .after
                .map_or(0, |peer| peers.partition_point(|c| c.peer_account <= peer));
            let peer = peers
                .get(index)
                .ok_or(MailboxError::StateChanged)?
                .peer_account;
            for service in &stores {
                match bind(&tx, &current, peer, *service, cursor.epoch) {
                    Ok(inserted) => changed |= inserted,
                    Err(error @ (MailboxError::Store(_) | MailboxError::StateChanged)) => {
                        return Err(error);
                    }
                    Err(_) => issues += 1,
                }
            }
            cursor.after = Some(peer);
        }
        tx.commit()?;
        Ok(ReceiveBindingRepair {
            after: Some(cursor),
            changed,
            issues,
        })
    }
}

fn next_epoch(
    tx: &redb::WriteTransaction,
    account: AccountId,
    epoch: u32,
    current: u32,
) -> MailboxResult<Option<u32>> {
    let table = tx.open_table(schema::MAILBOX_RETAINED_SECRETS)?;
    let end = if epoch == current {
        [account.as_bytes().as_slice(), &[255; 5]].concat()
    } else {
        owner::secret_key(account, epoch)
    };
    for item in table
        .range(account.as_bytes().as_slice()..end.as_slice())?
        .rev()
        .take(2)
    {
        let (key, _) = item?;
        let epoch: [u8; 4] = key
            .value()
            .get(32..)
            .ok_or(MailboxError::Integrity("retained receive binding key"))?
            .try_into()
            .map_err(|_| MailboxError::Integrity("retained receive binding key"))?;
        let epoch = u32::from_be_bytes(epoch);
        if epoch != current {
            return Ok(Some(epoch));
        }
    }
    Ok(None)
}

fn bind(
    tx: &redb::WriteTransaction,
    current: &CurrentControlImage,
    peer: AccountId,
    service: StoreId,
    epoch: u32,
) -> MailboxResult<bool> {
    let account = current.row.account;
    let mrs = if epoch == current.row.epoch {
        current.row.mrs
    } else {
        let bytes = tx
            .open_table(schema::MAILBOX_RETAINED_SECRETS)?
            .get(owner::secret_key(account, epoch).as_slice())?
            .ok_or(MailboxError::StateChanged)?
            .value()
            .to_vec();
        let row: ClientRetainedSecretRow = decode_canonical_body(&bytes)?;
        let retained = row.secret.decode()?;
        if row.account != account || retained.epoch != epoch {
            return Err(MailboxError::Integrity("retained receive binding identity"));
        }
        retained.mrs
    };
    let secret = MailboxSecret::from_bytes(Zeroizing::new(mrs));
    let bytes = tx
        .open_table(schema::MAILBOX_STORE_CONTROL)?
        .get(owner::store_key(account, service).as_slice())?
        .ok_or(MailboxError::PendingAuthority)?
        .value()
        .to_vec();
    let control: ClientStoreControlRow = decode_canonical_body(&bytes)?;
    if control.account != account || control.store != service {
        return Err(MailboxError::Integrity("receive binding store identity"));
    }
    let grant = secret.grant_id(service, control.roster.decode()?.allocation, peer)?;
    if let Some(bytes) = tx
        .open_table(schema::MAILBOX_OWN_GRANTS)?
        .get(binding_key(account, service, grant).as_slice())?
    {
        let row: ClientGrantOwnerRow = decode_canonical_body(bytes.value())?;
        if row.account != account || row.store != service || row.grant != grant || row.peer != peer
        {
            return Err(MailboxError::Integrity("receive binding identity"));
        }
        return Ok(false);
    }
    let Some(bytes) = tx
        .open_table(schema::MAILBOX_OWN_GRANTS)?
        .get(owner::grant_decision_key(account, service, GrantKind::WRITE, grant).as_slice())?
        .map(|v| v.value().to_vec())
    else {
        return Ok(false);
    };
    let decision = CanonicalBytes::from_bytes(bytes)?;
    bind_epoch_in_write(
        tx,
        peer,
        service,
        current,
        &control,
        (epoch, secret),
        decision,
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests;
