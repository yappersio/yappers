//! One owner installation preserves signed roster floors and exact grant-policy revisions.

use super::*;
use hub_core::mailbox::sync_types::RetainedSecret;

pub(in crate::mailbox) fn apply(
    tx: &redb::WriteTransaction,
    prepared: &PreparedControlImage,
) -> MailboxResult<()> {
    let state = &prepared.state;
    let key = owner_key(state.account);
    let previous = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(key.as_slice())?
        .map(|v| v.value().to_vec());
    if previous.as_ref().map(|v| *blake3::hash(v).as_bytes()) != prepared.expected {
        return Err(MailboxError::StateChanged);
    }
    let old = previous
        .as_ref()
        .map(|v| decode_canonical_body::<ClientControlRow>(v))
        .transpose()?;
    super::additive::validate(tx, old.as_ref(), state)?;
    super::sync_header::retain(tx, state)?;
    for bytes in state.rosters.as_slice() {
        let roster = bytes.decode()?;
        let key = store_key(state.account, roster.store_id);
        let old = tx
            .open_table(schema::MAILBOX_STORE_CONTROL)?
            .get(key.as_slice())?
            .map(|v| decode_canonical_body::<ClientStoreControlRow>(v.value()))
            .transpose()?;
        if let Some(old) = &old {
            let prior = old.roster.decode()?;
            if prior.allocation != roster.allocation
                || prior.recovery_key != roster.recovery_key
                || prior.recovery_encryption_key != roster.recovery_encryption_key
            {
                return Err(MailboxError::Conflict);
            }
            if prior.revision > roster.revision {
                continue;
            }
            if roster.epoch < prior.epoch {
                return Err(MailboxError::Conflict);
            }
            if prior.revision == roster.revision && old.roster.as_bytes() != bytes.as_bytes() {
                return Err(MailboxError::Conflict);
            }
        }
        let changed = old
            .as_ref()
            .is_none_or(|prior| prior.roster.as_bytes() != bytes.as_bytes());
        let row = ClientStoreControlRow {
            account: state.account,
            store: roster.store_id,
            roster: bytes.clone(),
            incarnation: old.as_ref().map_or([0; 16], |v| v.incarnation),
            control_revision: old.as_ref().map_or(0, |v| v.control_revision),
            ready: false,
            grant_digest: old.as_ref().map_or([0; 32], |v| v.grant_digest),
            ext: old.map_or_else(Default::default, |v| v.ext),
        };
        if changed {
            super::super::revision::bump(tx, state.account)?;
        }
        persistence::put(
            tx,
            schema::MAILBOX_STORE_CONTROL,
            &key,
            &encode_canonical_body(&row)?,
        )?;
    }
    for incoming in state.grants.as_slice() {
        super::grants::merge(tx, state.account, &incoming.decode()?)?;
    }
    for secret in state.retained.as_slice() {
        let new = secret.decode()?;
        let key = secret_key(state.account, new.epoch);
        let old = tx
            .open_table(schema::MAILBOX_RETAINED_SECRETS)?
            .get(key.as_slice())?
            .map(|v| decode_canonical_body::<ClientRetainedSecretRow>(v.value()))
            .transpose()?;
        let retained = if let Some(old) = &old {
            let old = old.secret.decode()?;
            if old.mrs != new.mrs {
                return Err(MailboxError::Conflict);
            }
            RetainedSecret {
                mrs: old.mrs,
                epoch: old.epoch,
                last_not_after: old.last_not_after.max(new.last_not_after),
                ext: old.ext,
            }
        } else {
            new
        };
        let changed = old
            .as_ref()
            .is_none_or(|prior| prior.secret.decode().is_ok_and(|prior| prior != retained));
        let row = ClientRetainedSecretRow {
            account: state.account,
            secret: CanonicalBytes::from_value(&retained)?,
            ext: old.map_or_else(Default::default, |v| v.ext),
        };
        if changed {
            super::super::revision::bump(tx, state.account)?;
        }
        persistence::put(
            tx,
            schema::MAILBOX_RETAINED_SECRETS,
            &key,
            &encode_canonical_body(&row)?,
        )?;
    }
    for certificate in state.certificates.as_slice() {
        super::certificates::retain(tx, state.account, certificate)?;
    }
    for received in state.received.as_slice() {
        crate::mailbox::restore::retain_received(tx, state.account, received)?;
    }
    let row = super::components::merge(old.as_ref(), prepared)?;
    super::sources::retain(tx, prepared)?;
    retain_request(tx, prepared)?;
    let encoded = encode_canonical_body(&row)?;
    if previous.as_deref() != Some(encoded.as_slice()) {
        super::super::revision::bump(tx, state.account)?;
    }
    persistence::put(tx, schema::MAILBOX_CONTROL, &key, &encoded)?;
    crate::mailbox::initial_setup::complete(tx, state.account)?;
    for exact in state.rosters.as_slice() {
        crate::mailbox::enrollment::complete_in_write(tx, state.account, &exact.decode()?)?;
    }
    Ok(())
}

fn retain_request(
    tx: &redb::WriteTransaction,
    prepared: &PreparedControlImage,
) -> MailboxResult<()> {
    use hub_core::mailbox::storage_types::client_control::ClientRequestKeyRow;
    let state = &prepared.state;
    let key = [
        b"request-key/".as_slice(),
        state.account.as_bytes(),
        &state.request_epoch.to_be_bytes(),
    ]
    .concat();
    let old = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(key.as_slice())?
        .map(|v| decode_canonical_body::<ClientRequestKeyRow>(v.value()))
        .transpose()?;
    if let Some(old) = old {
        if old.account != state.account
            || old.epoch != state.request_epoch
            || old.mrs != prepared.request_mrs
            || super::components::request_identity(&old.bootstrap.decode()?)?
                != super::components::request_identity(&state.root_bootstrap.decode()?)?
        {
            return Err(MailboxError::Conflict);
        }
        return Ok(());
    }
    let row = ClientRequestKeyRow {
        account: state.account,
        mrs: prepared.request_mrs,
        epoch: state.request_epoch,
        bootstrap: state.root_bootstrap.clone(),
        ext: Default::default(),
    };
    persistence::put(
        tx,
        schema::MAILBOX_CONTROL,
        &key,
        &encode_canonical_body(&row)?,
    )
}
