//! A secondary point index references accepted own DEVICE_ACTIVATED envelopes.
//! Index values are scalar operation IDs, not a new stored body or authority.
//! Every use rereads and verifies the original canonical operation and root rule.
use super::*;
use hub_core::{
    governance::{DeviceActivatedPayload, GovernanceEnvelope},
    mailbox::provisioning::ActivationRule,
};

impl MailboxRepository<'_> {
    /// Returns the original accepted own activation matching this certified device.
    /// This historical proof grants no current membership or slot permission.
    pub fn accepted_device_activation(
        &self,
        account: AccountId,
        rule: &ActivationRule,
    ) -> MailboxResult<Option<CanonicalBytes<GovernanceEnvelope, 2048>>> {
        let read = self.store.database().begin_read()?;
        accepted(account, account, rule, &mut |table, key| {
            Ok(read
                .open_table(table)?
                .get(key)?
                .map(|value| value.value().to_vec()))
        })
    }
}

/// Indexes an accepted bounded activation in the same current-authority transaction.
pub(super) fn retain(
    tx: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    operation: &GovernanceEnvelope,
    witness: &ValidatedMailboxAuthority,
) -> MailboxResult<()> {
    if account != peer
        || !operation
            .unsigned
            .id_body
            .is_known_action(hub_core::wire::GovernanceActionKind::DEVICE_ACTIVATED)
    {
        return Ok(());
    }
    let payload = decode_canonical_body::<DeviceActivatedPayload>(
        operation.unsigned.id_body.action_payload.as_slice(),
    )?;
    if !witness.manifest().is_ok_and(|manifest| {
        manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == payload.device_id
                    && entry.device_generation == payload.device_generation
            })
    }) || encode_canonical_body(operation)?.len() > 2048
    {
        return Ok(());
    }
    let index = key(
        account,
        peer,
        payload.device_id,
        payload.authorization_op_id.as_bytes(),
    );
    let old = tx
        .open_table(schema::MAILBOX_AUTHORITIES)?
        .get(index.as_slice())?
        .map(|value| {
            <[u8; 32]>::try_from(value.value())
                .map_err(|_| MailboxError::Integrity("activation index identity"))
        })
        .transpose()?;
    let selected = old.map_or(operation.unsigned.governance_op_id.into_bytes(), |old| {
        old.min(operation.unsigned.governance_op_id.into_bytes())
    });
    persistence::put(tx, schema::MAILBOX_AUTHORITIES, &index, &selected)
}

/// Verifies the indexed original proof; callers separately enforce current own membership.
pub(in crate::mailbox) fn accepted(
    account: AccountId,
    peer: AccountId,
    rule: &ActivationRule,
    get: &mut impl FnMut(schema::BytesTable, &[u8]) -> MailboxResult<Option<Vec<u8>>>,
) -> MailboxResult<Option<CanonicalBytes<GovernanceEnvelope, 2048>>> {
    if account != peer || rule.account != account {
        return Err(MailboxError::StateChanged);
    }
    let Some(id) = get(
        schema::MAILBOX_AUTHORITIES,
        &key(account, peer, rule.device, &rule.authorization_id),
    )?
    else {
        return Ok(None);
    };
    let id: [u8; 32] = id
        .as_slice()
        .try_into()
        .map_err(|_| MailboxError::Integrity("activation index identity"))?;
    let source = [prefix(1, account, peer).as_slice(), id.as_slice()].concat();
    let bytes = get(schema::MAILBOX_AUTHORITIES, &source)?
        .ok_or(MailboxError::Integrity("activation index source missing"))?;
    let exact = CanonicalBytes::<GovernanceEnvelope, 2048>::from_bytes(bytes)?;
    let operation = exact.decode()?;
    if operation.unsigned.governance_op_id.as_bytes() != &id {
        return Err(MailboxError::Integrity("activation index source identity"));
    }
    hub_crypto::mailbox::verify_activation(rule, &operation)?;
    Ok(Some(exact))
}

fn key(account: AccountId, peer: AccountId, device: DeviceId, authorization: &[u8; 32]) -> Vec<u8> {
    [
        b"activation/".as_slice(),
        account.as_bytes(),
        peer.as_bytes(),
        device.as_bytes(),
        authorization.as_slice(),
    ]
    .concat()
}
