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
        for exact in prior.slots.as_slice() {
            if incoming.slots.as_slice().contains(exact) {
                continue;
            }
            let slot = exact.decode()?;
            // Claim 6: a newer roster may bind a held slot to its device, and may drop a slot
            // whose bound device installed revocation evidence covers; nothing else leaves.
            let rebound = incoming.slots.as_slice().iter().any(|candidate| {
                candidate.decode().is_ok_and(|candidate| {
                    slot.device().is_none()
                        && candidate.slot == slot.slot
                        && candidate.slot_key == slot.slot_key
                        && candidate.pending == slot.pending
                        && candidate.activation_rule == slot.activation_rule
                })
            });
            if rebound {
                continue;
            }
            let Some((device, generation)) = slot.device() else {
                return Err(MailboxError::Conflict);
            };
            // The image's signer may hold the revocation before this device does: defer it
            // (retained, retried once the authority catches up) instead of refusing it, since a
            // refused sync digest is never interpreted again at this format level.
            if !super::super::own_device_revoked_in_write(tx, state.account, device, generation)? {
                return Err(MailboxError::PendingAuthority);
            }
        }
    }
    Ok(())
}
