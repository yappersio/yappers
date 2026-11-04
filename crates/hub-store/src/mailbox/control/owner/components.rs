//! Independent root-authenticated key epochs converge without synthesizing signed bootstrap bodies.

use super::*;
use hub_crypto::mailbox::{
    MailboxSecret, MailboxSigningKey, PersistentDomain, authority_access_hash, verify_persistent,
    verify_request_bootstrap,
};
use zeroize::Zeroizing;

pub(super) fn source(
    state: &MailboxSyncState,
    pins: &impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> MailboxResult<([u8; 32], [u8; 32])> {
    let bootstrap = state.root_bootstrap.decode()?;
    let locator = state.own_authority.decode()?;
    if state.ext.key_epoch(state.authority_epoch) == 0
        || state.ext.key_epoch(state.authority_epoch) > state.authority_epoch
        || bootstrap
            .ext
            .authority_epoch
            .unwrap_or(state.ext.key_epoch(state.authority_epoch))
            != state.authority_epoch
        || state.authority_epoch == 0
        || state.request_epoch == 0
        || bootstrap.epoch != state.request_epoch
    {
        return Err(MailboxError::InvalidInput("owner key epochs"));
    }
    verify_request_bootstrap(
        state.account,
        &bootstrap.unsigned_bytes()?,
        bootstrap.root_signature,
    )?;
    let mut stores = std::collections::BTreeSet::new();
    for bytes in locator.routes.as_slice() {
        let introduction = bytes.decode()?.store.decode()?;
        let pin = pins(introduction.store_id).ok_or(MailboxError::PendingAuthority)?;
        if pin.as_bytes() != &introduction.service_key {
            return Err(MailboxError::InvalidInput("authority service pin"));
        }
        verify_persistent(
            pin,
            PersistentDomain::StoreIntroduction,
            &[],
            &introduction.unsigned_bytes()?,
            introduction.signature,
        )?;
        stores.insert(introduction.store_id);
    }
    if access_hash(&locator)? != bootstrap.authority_access_hash
        || bootstrap
            .entries
            .as_slice()
            .iter()
            .any(|e| e.decode().map_or(true, |e| !stores.contains(&e.store_id)))
    {
        return Err(MailboxError::InvalidInput("root authority access binding"));
    }
    let mut candidates = vec![state.mrs];
    for bytes in state.retained.as_slice() {
        let secret = bytes.decode()?;
        if !candidates.contains(&secret.mrs) {
            candidates.push(secret.mrs);
        }
    }
    let mut authority = None;
    let mut request = None;
    for bytes in candidates {
        let secret = MailboxSecret::from_bytes(Zeroizing::new(bytes));
        if secret
            .authority_seal_key(state.ext.key_epoch(state.authority_epoch))?
            .as_ref()
            == locator.seal_key
        {
            let mut matches = true;
            for route in locator.routes.as_slice() {
                let route = route.decode()?;
                let store = route.store.decode()?.store_id;
                let read =
                    secret.authority_read_key(store, state.ext.key_epoch(state.authority_epoch))?;
                let roster = state
                    .rosters
                    .as_slice()
                    .iter()
                    .map(|v| v.decode())
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    .find(|roster| roster.store_id == store)
                    .ok_or(MailboxError::PendingAuthority)?;
                if read.export_seed().as_ref() != route.read_seed
                    || hub_crypto::mailbox::authority_read_id(roster.allocation, read.public_key())?
                        != route.read_grant
                {
                    matches = false;
                    break;
                }
            }
            if matches {
                authority = Some(bytes);
            }
        }
        if *secret
            .request_key(state.request_epoch)?
            .public_key()
            .as_bytes()
            == bootstrap.request_key
            && secret.request_copy_key(state.request_epoch)?.as_ref() == bootstrap.copy_key
            && secret.invitation(state.request_epoch)?.as_ref() == bootstrap.invitation_token
        {
            let mut matches = true;
            for entry in bootstrap.entries.as_slice() {
                let entry = entry.decode()?;
                let roster = state
                    .rosters
                    .as_slice()
                    .iter()
                    .map(|v| v.decode())
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    .find(|r| r.store_id == entry.store_id)
                    .ok_or(MailboxError::PendingAuthority)?;
                if secret.request_entry(entry.store_id, roster.allocation, state.request_epoch)?
                    != entry.entry_id
                {
                    matches = false;
                    break;
                }
            }
            if matches {
                request = Some(bytes);
            }
        }
    }
    Ok((
        authority.ok_or(MailboxError::PendingAuthority)?,
        request.ok_or(MailboxError::PendingAuthority)?,
    ))
}

pub(super) fn merge(
    old: Option<&ClientControlRow>,
    prepared: &PreparedControlImage,
) -> MailboxResult<ClientControlRow> {
    let state = &prepared.state;
    let mut row = old.cloned().unwrap_or(ClientControlRow {
        account: state.account,
        mrs: state.mrs,
        authority_mrs: prepared.authority_mrs,
        request_mrs: prepared.request_mrs,
        epoch: state.epoch,
        authority_epoch: state.authority_epoch,
        request_epoch: state.request_epoch,
        publisher_revision: state.publisher_revision,
        own_authority: state.own_authority.clone(),
        root_bootstrap: state.root_bootstrap.clone(),
        bootstrap_authority_epoch: state.authority_epoch,
        request_authority: state.own_authority.clone(),
        discovery_ready: true,
        ext: hub_core::mailbox::sync_types::AuthorityKeyGeneration {
            key_epoch: state.ext.key_epoch,
            initial_selection: state.ext.initial_selection,
            ..Default::default()
        },
    });
    if row.ext.initial_selection.is_none() {
        row.ext.initial_selection = state.ext.initial_selection;
    }
    if row.account != state.account {
        return Err(MailboxError::Conflict);
    }
    if state.epoch == row.epoch && state.mrs != row.mrs {
        return Err(MailboxError::Conflict);
    }
    if state.epoch > row.epoch {
        row.epoch = state.epoch;
        row.mrs = state.mrs;
    }
    if state.authority_epoch == row.authority_epoch {
        if state.ext.key_epoch(state.authority_epoch) != row.ext.key_epoch(row.authority_epoch)
            || prepared.authority_mrs != row.authority_mrs
            || access_hash(&state.own_authority.decode()?)?
                != access_hash(&row.own_authority.decode()?)?
        {
            return Err(MailboxError::Conflict);
        }
        // Equal access components can carry different mutable snapshot/endpoint hints.
        // Keep the exact known locator until a separately verified publication installs its successor.
    } else if state.authority_epoch > row.authority_epoch {
        row.authority_epoch = state.authority_epoch;
        row.ext.key_epoch = state.ext.key_epoch;
        row.authority_mrs = prepared.authority_mrs;
        row.own_authority = state.own_authority.clone();
    }
    if state.request_epoch == row.request_epoch {
        if prepared.request_mrs != row.request_mrs
            || request_identity(&state.root_bootstrap.decode()?)?
                != request_identity(&row.root_bootstrap.decode()?)?
        {
            return Err(MailboxError::Conflict);
        }
        if state.authority_epoch == row.bootstrap_authority_epoch
            && state.root_bootstrap.as_bytes() != row.root_bootstrap.as_bytes()
        {
            return Err(MailboxError::Conflict);
        }
    }
    if state.request_epoch > row.request_epoch
        || (state.request_epoch == row.request_epoch
            && state.authority_epoch > row.bootstrap_authority_epoch)
    {
        row.request_epoch = state.request_epoch;
        row.request_mrs = prepared.request_mrs;
        row.root_bootstrap = state.root_bootstrap.clone();
        row.bootstrap_authority_epoch = state.authority_epoch;
        row.request_authority = state.own_authority.clone();
    }
    row.publisher_revision = row.publisher_revision.max(state.publisher_revision);
    row.discovery_ready = access_hash(&row.own_authority.decode()?)?
        == row.root_bootstrap.decode()?.authority_access_hash;
    Ok(row)
}
pub(in crate::mailbox) fn access_hash(
    locator: &hub_core::mailbox::authority::AuthorityLocator,
) -> MailboxResult<[u8; 32]> {
    let mut tuples = Vec::new();
    for route in locator.routes.as_slice() {
        let route = route.decode()?;
        let intro = route.store.decode()?;
        let read = MailboxSigningKey::from_seed(Zeroizing::new(route.read_seed)).public_key();
        let tuple = [
            intro.store_id.as_bytes().as_slice(),
            intro.service_key.as_slice(),
            route.read_grant.as_bytes(),
            read.as_bytes(),
        ]
        .concat();
        tuples.push(
            tuple
                .try_into()
                .map_err(|_| MailboxError::Integrity("authority access tuple"))?,
        );
    }
    Ok(authority_access_hash(&locator.seal_key, &tuples)?)
}
pub(super) fn request_identity(
    value: &hub_core::mailbox::request::RequestBootstrap,
) -> MailboxResult<Vec<u8>> {
    // Comparison only: access hash has its own independent authenticated epoch;
    // the original signed body is always retained, never rewritten or re-signed.
    let mut comparison = value.clone();
    comparison.authority_access_hash = [0; 32];
    comparison.root_signature = hub_core::wire::Ed25519Signature::from_bytes([0; 64]);
    Ok(encode_canonical_body(&comparison)?)
}
