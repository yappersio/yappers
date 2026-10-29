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
