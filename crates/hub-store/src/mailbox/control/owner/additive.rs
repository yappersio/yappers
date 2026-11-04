//! Root-approved provider changes may preserve authority access and allocation encryption.
use super::*;

pub(super) fn validate(
    tx: &redb::WriteTransaction,
    old: Option<&ClientControlRow>,
    state: &MailboxSyncState,
) -> MailboxResult<()> {
    let Some(old) = old.filter(|old| state.authority_epoch > old.authority_epoch) else {
        return Ok(());
    };
    let before = old.own_authority.decode()?;
    let after = state.own_authority.decode()?;
    let previous_key_epoch = old.ext.key_epoch(old.authority_epoch);
    let key_epoch = state.ext.key_epoch(state.authority_epoch);
    if key_epoch > previous_key_epoch {
        return Ok(());
    }
    if key_epoch < previous_key_epoch
        || before.seal_key != after.seal_key
        || state.epoch != old.epoch
        || state.mrs != old.mrs
    {
        return Err(MailboxError::Conflict);
    }
    for exact in before.routes.as_slice() {
        let route = exact.decode()?;
        let intro = route.store.decode()?;
        if !after.routes.as_slice().iter().any(|candidate| {
            candidate.decode().is_ok_and(|route| {
                route
                    .store
                    .decode()
                    .is_ok_and(|store| store.store_id == intro.store_id)
            })
        }) {
            continue;
        }
        let matching = after.routes.as_slice().iter().any(|exact| {
            exact.decode().is_ok_and(|candidate| {
                candidate.read_grant == route.read_grant
                    && candidate.read_seed == route.read_seed
                    && candidate.store.decode().is_ok_and(|value| {
                        value.store_id == intro.store_id && value.service_key == intro.service_key
                    })
            })
        });
        if !matching {
            return Err(MailboxError::Conflict);
        }
    }
    retains_device_slots(tx, state)
}

fn retains_device_slots(
    tx: &redb::WriteTransaction,
    state: &MailboxSyncState,
) -> MailboxResult<()> {
    for exact in state.rosters.as_slice() {
        let incoming = exact.decode()?;
        let prior = tx
            .open_table(schema::MAILBOX_STORE_CONTROL)?
            .get(store_key(state.account, incoming.store_id).as_slice())?
            .map(|v| decode_canonical_body::<ClientStoreControlRow>(v.value()))
            .transpose()?;
        let Some(prior) = prior else {
            continue;
        };
        let prior = prior.roster.decode()?;
        if incoming.revision < prior.revision {
            continue;
        }
        if !prior
            .slots
            .as_slice()
            .iter()
            .all(|slot| incoming.slots.as_slice().contains(slot))
        {
            return Err(MailboxError::Conflict);
        }
    }
    Ok(())
}
