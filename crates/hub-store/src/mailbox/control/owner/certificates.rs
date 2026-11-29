//! Preferred certificate retention shared by sync and atomic root pairing.
use super::*;
use hub_core::mailbox::ticket::DeviceCertificate;

impl MailboxRepository<'_> {
    /// Reads the preferred exact root-verified certificate for one device.
    /// This point read does not establish current membership, select a roster or
    /// unlock root authority; callers retain their separate current-owner witness.
    /// Future critical certificate fields remain typed unsupported evidence.
    pub fn preferred_device_certificate(
        &self,
        account: AccountId,
        device: DeviceId,
    ) -> MailboxResult<Option<CanonicalBytes<DeviceCertificate, 262>>> {
        let read = self.store.database().begin_read()?;
        let key = [
            b"certificate/".as_slice(),
            account.as_bytes(),
            device.as_bytes(),
        ]
        .concat();
        let certificate = read
            .open_table(schema::MAILBOX_CONTROL)?
            .get(key.as_slice())?
            .map(|value| {
                CanonicalBytes::<DeviceCertificate, 262>::from_bytes(value.value().to_vec())
            })
            .transpose()?;
        if let Some(exact) = &certificate {
            let value = exact.decode()?;
            if value.device_id != device {
                return Err(MailboxError::Integrity("preferred certificate identity"));
            }
            verify_certificate(account, &value)?;
        }
        Ok(certificate)
    }
}

pub(in crate::mailbox) fn retain(
    tx: &redb::WriteTransaction,
    account: AccountId,
    certificate: &CanonicalBytes<DeviceCertificate, 262>,
) -> MailboxResult<()> {
    let cert = certificate.decode()?;
    // A revoked device's certificate is never kept again: a stale image naming it would
    // otherwise bring back what the revocation released (claim 6).
    if super::super::own_device_revoked_in_write(
        tx,
        account,
        cert.device_id,
        cert.device_generation,
    )? {
        return Ok(());
    }
    let key = [
        b"certificate/".as_slice(),
        account.as_bytes(),
        cert.device_id.as_bytes(),
    ]
    .concat();
    let prior = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(key.as_slice())?
        .map(|v| v.value().to_vec());
    if let Some(prior) = &prior {
        let old = decode_canonical_body::<hub_core::mailbox::ticket::DeviceCertificate>(prior)?;
        if old.device_generation > cert.device_generation {
            return Ok(());
        }
        if old.device_generation == cert.device_generation {
            if old.device_id != cert.device_id
                || old.signing_key != cert.signing_key
                || old.encryption_key != cert.encryption_key
                || old.authorization_id != cert.authorization_id
            {
                return Err(MailboxError::Conflict);
            }
            if !old.pending && cert.pending {
                return Ok(());
            }
            if old.pending == cert.pending && prior != certificate.as_bytes() {
                return Err(MailboxError::Conflict);
            }
        }
    }
    if prior.as_deref() != Some(certificate.as_bytes()) {
        super::super::revision::bump(tx, account)?;
    }
    persistence::put(tx, schema::MAILBOX_CONTROL, &key, certificate.as_bytes())?;
    Ok(())
}

/// Drops every certificate row of the account's own devices that installed revocation evidence
/// covers. Lifetime device churn then never grows the rows: only devices still authorized keep
/// one, within the sync image's certificate bound. Runs in the authority install, after its
/// revocation floors are written, so every device converges on the same rows.
pub(in crate::mailbox) fn release_revoked_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
) -> MailboxResult<()> {
    let prefix = [b"certificate/".as_slice(), account.as_bytes()].concat();
    let mut held = Vec::new();
    {
        let table = tx.open_table(schema::MAILBOX_CONTROL)?;
        for entry in table.range(prefix.as_slice()..)? {
            let (key, value) = entry?;
            if !key.value().starts_with(prefix.as_slice()) {
                break;
            }
            let cert = decode_canonical_body::<DeviceCertificate>(value.value())?;
            held.push((key.value().to_vec(), cert.device_id, cert.device_generation));
        }
    }
    let mut released = false;
    for (key, device, generation) in held {
        if super::super::own_device_revoked_in_write(tx, account, device, generation)? {
            persistence::remove(tx, schema::MAILBOX_CONTROL, &key)?;
            released = true;
        }
    }
    if released {
        super::super::revision::bump(tx, account)?;
    }
    Ok(())
}
