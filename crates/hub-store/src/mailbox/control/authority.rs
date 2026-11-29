//! Complete evidence unions prepare outside the writer and install under an exact CAS.

use super::*;
use hub_core::{bounded::BoundedVec, governance::GovernanceEnvelope};

/// Closed authority union bound to one durable database generation and previous fingerprint.
#[derive(Clone)]
pub struct PreparedAuthority {
    account: AccountId,
    peer: AccountId,
    generation: u64,
    expected: Option<[u8; 32]>,
    row: ClientAuthorityRow,
    witness: ValidatedMailboxAuthority,
}
impl std::fmt::Debug for PreparedAuthority {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("PreparedAuthority")
            .finish_non_exhaustive()
    }
}
impl PreparedAuthority {
    pub(crate) const fn local_account(&self) -> AccountId {
        self.account
    }
    pub(crate) const fn database_generation(&self) -> u64 {
        self.generation
    }
    pub(crate) const fn expected_fingerprint(&self) -> Option<[u8; 32]> {
        self.expected
    }
    /// Complete authenticated union to use for subsequent control verification.
    pub fn authority(&self) -> &ValidatedMailboxAuthority {
        &self.witness
    }
}
impl MailboxRepository<'_> {
    /// Unions accepted evidence; publication revision never chooses between causal sources.
    pub fn prepare_control_authority(
        &self,
        account: AccountId,
        incoming: ValidatedMailboxAuthority,
    ) -> MailboxResult<PreparedAuthority> {
        let peer = incoming.account();
        let database = self.store.database();
        let generation = database.generation();
        let read = database.begin_read()?;
        let prior = load(&read, account, peer)?;
        let expected = prior.as_ref().map(|(row, _)| row.fingerprint);
        let witness = match &prior {
            Some((_, old)) => old.union(&incoming)?,
            None => incoming,
        };
        let revision = prior.as_ref().map_or(Ok(1), |(row, _)| {
            row.revision
                .checked_add(1)
                .ok_or(MailboxError::Integrity("authority revision"))
        })?;
        let operation_bytes = witness.operations().iter().try_fold(0_u64, |total, op| {
            total
                .checked_add(
                    u64::try_from(encode_canonical_body(op)?.len())
                        .map_err(|_| MailboxError::Capacity(MailboxPool::Control))?,
                )
                .ok_or(MailboxError::Capacity(MailboxPool::Control))
        })?;
        let manifest = witness
            .manifest()
            .ok()
            .map(CanonicalBytes::from_value)
            .transpose()?;
        let row = ClientAuthorityRow {
            account,
            peer,
            fingerprint: witness.fingerprint(),
            revision,
            operations: u32::try_from(witness.generation())
                .map_err(|_| MailboxError::Capacity(MailboxPool::Control))?,
            operation_bytes,
            read_only: false,
            format_level: hub_core::FORMAT_LEVEL,
            manifest,
            heads: BoundedVec::new(
                witness
                    .governance_heads()
                    .iter()
                    .map(|id| id.into_bytes())
                    .collect(),
            )
            .map_err(|_| MailboxError::Capacity(MailboxPool::Control))?,
            ext: prior.map_or_else(Default::default, |(row, _)| row.ext),
        };
        Ok(PreparedAuthority {
            account,
            peer,
            generation,
            expected,
            row,
            witness,
        })
    }
    /// Atomically replaces exact evidence and derived point indexes after rechecking the CAS.
    pub fn install_control_authority(&self, prepared: PreparedAuthority) -> MailboxResult<()> {
        let database = self.store.database();
        if database.generation() != prepared.generation {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&database)?;
        apply_authority_in_write(&tx, &prepared)?;
        tx.commit()?;
        Ok(())
    }
}
pub(crate) fn apply_authority_in_write(
    tx: &redb::WriteTransaction,
    prepared: &PreparedAuthority,
) -> MailboxResult<()> {
    check_control_authority_in_write(tx, prepared.account, prepared.peer, prepared.expected)?;
    install(tx, prepared)
}

/// The shared peer-governance writer may already have installed this exact closed projection.
/// Pairing/owner CAS remains strict; equivalent cache state supplies no additional permission.
pub(crate) fn authority_is_current_in_write(
    tx: &redb::WriteTransaction,
    prepared: &PreparedAuthority,
) -> MailboxResult<bool> {
    let current = tx
        .open_table(schema::MAILBOX_AUTHORITIES)?
        .get(meta_key(prepared.account, prepared.peer).as_slice())?
        .map(|value| decode_canonical_body::<ClientAuthorityRow>(value.value()))
        .transpose()?;
    Ok(current.is_some_and(|row| {
        row.account == prepared.account
            && row.peer == prepared.peer
            && !row.read_only
            && row.fingerprint == prepared.row.fingerprint
            && row.manifest == prepared.row.manifest
    }))
}

fn install(tx: &redb::WriteTransaction, prepared: &PreparedAuthority) -> MailboxResult<()> {
    if prepared.account == prepared.peer {
        super::super::sync_state::source::release_revoked_in_write(
            tx,
            prepared.account,
            &prepared.witness,
        )?;
    }
    for operation in prepared.witness.operations() {
        let key = [
            prefix(1, prepared.account, prepared.peer).as_slice(),
            operation.unsigned.governance_op_id.as_bytes(),
        ]
        .concat();
        let encoded = encode_canonical_body(operation)?;
        let old = tx
            .open_table(schema::MAILBOX_AUTHORITIES)?
            .get(key.as_slice())?
            .map(|v| v.value().to_vec());
        if let Some(old) = old {
            if old != encoded {
                return Err(MailboxError::ImmutableConflict);
            }
        } else {
            persistence::put(tx, schema::MAILBOX_AUTHORITIES, &key, &encoded)?;
        }
        super::activation::retain(
            tx,
            prepared.account,
            prepared.peer,
            operation,
            &prepared.witness,
        )?;
    }
    for (device, generation) in prepared.witness.revocation_floors() {
        let key = revocation_key(prepared.account, prepared.peer, device);
        let old = tx
            .open_table(schema::MAILBOX_AUTHORITIES)?
            .get(key.as_slice())?
            .map(|v| decode_canonical_body::<ClientRevocationRow>(v.value()))
            .transpose()?;
        if old.as_ref().is_some_and(|old| old.generation > generation) {
            return Err(MailboxError::Integrity("revocation floor regressed"));
        }
        let row = ClientRevocationRow {
            account: prepared.account,
            peer: prepared.peer,
            device,
            generation,
            ext: old.map_or_else(Default::default, |row| row.ext),
        };
        persistence::put(
            tx,
            schema::MAILBOX_AUTHORITIES,
            &key,
            &encode_canonical_body(&row)?,
        )?;
    }
    if prepared.account == prepared.peer {
        super::owner::certificates::release_revoked_in_write(tx, prepared.account)?;
    }
    persistence::put(
        tx,
        schema::MAILBOX_AUTHORITIES,
        &meta_key(prepared.account, prepared.peer),
        &encode_canonical_body(&prepared.row)?,
    )
}
pub(super) fn load(
    read: &redb::ReadTransaction,
    account: AccountId,
    peer: AccountId,
) -> MailboxResult<Option<(ClientAuthorityRow, ValidatedMailboxAuthority)>> {
    let table = read.open_table(schema::MAILBOX_AUTHORITIES)?;
    let Some(row) = table
        .get(meta_key(account, peer).as_slice())?
        .map(|v| decode_canonical_body::<ClientAuthorityRow>(v.value()))
        .transpose()?
    else {
        return Ok(None);
    };
    check_meta(&row, account, peer)?;
    let start = prefix(1, account, peer);
    let mut end = start.clone();
    end.extend_from_slice(&[255; 64]);
    let mut operations = Vec::new();
    let mut bytes = 0_u64;
    for entry in table.range(start.as_slice()..end.as_slice())? {
        let (key, value) = entry?;
        bytes = bytes
            .checked_add(
                u64::try_from(value.value().len())
                    .map_err(|_| MailboxError::Integrity("authority bytes"))?,
            )
            .ok_or(MailboxError::Capacity(MailboxPool::Control))?;
        if operations.len() >= 100_000 || bytes > 64 * 1024 * 1024 {
            return Err(MailboxError::Capacity(MailboxPool::Control));
        }
        let operation = decode_canonical_body::<GovernanceEnvelope>(value.value())?;
        if !key
            .value()
            .ends_with(operation.unsigned.governance_op_id.as_bytes())
        {
            return Err(MailboxError::Integrity("authority operation key"));
        }
        operations.push(operation);
    }
    let mut witness = ValidatedMailboxAuthority::validate(peer, operations)?;
    if witness.fingerprint() != row.fingerprint
        || witness.generation() != row.operations as usize
        || bytes != row.operation_bytes
    {
        return Err(MailboxError::Integrity("authority commitment"));
    }
    if let Some(manifest) = &row.manifest {
        witness = witness.with_manifest(manifest.decode()?)?;
    }
    Ok(Some((row, witness)))
}
