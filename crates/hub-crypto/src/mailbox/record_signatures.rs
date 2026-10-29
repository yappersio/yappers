//! Typed record signatures. No I/O. I04/I07: record context and certified
//! publisher identity are checked before a signature can authorize publication.

use hub_core::{
    codec::decode_canonical_body,
    ids::AccountId,
    mailbox::{
        authority::AccountAuthorityStart,
        ids::{AllocationId, StoreId},
        records::{RecordHead, RecordKind, RecoveryMetadata, RecoveryStart},
    },
    wire::Ed25519PublicKey,
};

use super::{
    MailboxSigningKey, PersistentDomain, scalar, slot_id, verify_certificate, verify_persistent,
};
use crate::{CryptoError, DeviceKeyBundle};

impl MailboxSigningKey {
    /// Signs a head only with its derived publisher-slot key. The caller supplies
    /// the admitted allocation and must already have authorized this active slot.
    pub fn sign_record_head(
        &self,
        store: StoreId,
        allocation: AllocationId,
        mut head: RecordHead,
    ) -> Result<RecordHead, CryptoError> {
        crate::canonical::understood_body(&head)?;
        require_publisher_slot(self.public_key(), store, &head)?;
        head.signature = self.sign_persistent(
            PersistentDomain::Record,
            &[store.as_bytes(), allocation.as_bytes()],
            &head.unsigned_bytes().map_err(crate::canonical::error)?,
        )?;
        Ok(head)
    }
}

/// Verifies a signed head against the active slot key selected from the accepted
/// roster. Revision floors, CAS and page commitments remain store obligations.
pub fn verify_record_head(
    slot_key: Ed25519PublicKey,
    store: StoreId,
    allocation: AllocationId,
    head: &RecordHead,
) -> Result<(), CryptoError> {
    crate::canonical::understood_body(head)?;
    require_publisher_slot(slot_key, store, head)?;
    verify_persistent(
        slot_key,
        PersistentDomain::Record,
        &[store.as_bytes(), allocation.as_bytes()],
        &head.unsigned_bytes().map_err(crate::canonical::error)?,
        head.signature,
    )
}

fn require_publisher_slot(
    key: Ed25519PublicKey,
    store: StoreId,
    head: &RecordHead,
) -> Result<(), CryptoError> {
    if slot_id(key, store)? != head.publisher_slot {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    Ok(())
}

impl DeviceKeyBundle {
    /// Signs recovery metadata with the root-certified publishing device. The
    /// account reducer must separately accept the publisher's current governance.
    pub fn sign_mailbox_recovery_start(
        &self,
        account: AccountId,
        store: StoreId,
        head: &RecordHead,
        mut start: RecoveryStart,
    ) -> Result<RecoveryStart, CryptoError> {
        let context = recovery_context(account, store, head, &start)?;
        let certificate = start.publisher.decode().map_err(crate::canonical::error)?;
        super::issue_device::require_device(self, account, &certificate)?;
        let (seed, _) = self.secret_parts();
        let fields: Vec<&[u8]> = context.iter().map(Vec::as_slice).collect();
        start.signature = MailboxSigningKey::from_seed(seed).sign_persistent(
            PersistentDomain::RecoveryRecord,
            &fields,
            &start.unsigned_bytes().map_err(crate::canonical::error)?,
        )?;
        Ok(start)
    }

    /// Signs a compact-card authority snapshot with its root-certified publisher.
    /// Accepted governance and revocation checks remain the account reducer's job.
    pub fn sign_mailbox_account_authority_start(
        &self,
        mut start: AccountAuthorityStart,
    ) -> Result<AccountAuthorityStart, CryptoError> {
        crate::canonical::understood_body(&start)?;
        let certificate = start.publisher.decode().map_err(crate::canonical::error)?;
        super::issue_device::require_device(self, start.account, &certificate)?;
        let (seed, _) = self.secret_parts();
        start.signature = MailboxSigningKey::from_seed(seed).sign_persistent(
            PersistentDomain::AccountAuthority,
            &[],
            &start.unsigned_bytes().map_err(crate::canonical::error)?,
        )?;
        Ok(start)
    }
}

/// Verifies the publisher certificate and all eight recovery context fields.
/// The receiver must additionally validate gathered governance and revocations;
/// a root certificate by itself does not establish current device membership.
pub fn verify_recovery_start(
    account: AccountId,
    store: StoreId,
    head: &RecordHead,
    start: &RecoveryStart,
) -> Result<(), CryptoError> {
    let context = recovery_context(account, store, head, start)?;
    let certificate = start.publisher.decode().map_err(crate::canonical::error)?;
    let verified = verify_certificate(account, &certificate)?;
    let fields: Vec<&[u8]> = context.iter().map(Vec::as_slice).collect();
    verify_persistent(
        verified.signing_key(),
        PersistentDomain::RecoveryRecord,
        &fields,
        &start.unsigned_bytes().map_err(crate::canonical::error)?,
        start.signature,
    )
}

/// Verifies the expected account and its root-certified snapshot publisher.
/// Full governance, revocation and current-membership validation are separate.
pub fn verify_account_authority_start(
    account: AccountId,
    start: &AccountAuthorityStart,
) -> Result<(), CryptoError> {
    crate::canonical::understood_body(start)?;
    if start.account != account {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    let certificate = start.publisher.decode().map_err(crate::canonical::error)?;
    let verified = verify_certificate(account, &certificate)?;
    verify_persistent(
        verified.signing_key(),
        PersistentDomain::AccountAuthority,
        &[],
        &start.unsigned_bytes().map_err(crate::canonical::error)?,
        start.signature,
    )
}

// TX fields are exact fixed-width identifiers, then canonical Postcard u64/u32
// scalars. Hash the original metadata bytes, including unknown even extensions.
fn recovery_context(
    account: AccountId,
    store: StoreId,
    head: &RecordHead,
    start: &RecoveryStart,
) -> Result<[Vec<u8>; 8], CryptoError> {
    crate::canonical::understood_body(head)?;
    crate::canonical::understood_body(start)?;
    if head.kind != RecordKind::RECOVERY {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let metadata = decode_canonical_body::<RecoveryMetadata>(start.metadata.as_slice())
        .map_err(crate::canonical::error)?;
    if metadata
        .mailbox
        .decode()
        .map_err(crate::canonical::error)?
        .account
        != account
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    Ok([
        account.as_bytes().to_vec(),
        store.as_bytes().to_vec(),
        head.record_id.to_vec(),
        scalar(head.revision)?,
        blake3::hash(start.metadata.as_slice()).as_bytes().to_vec(),
        scalar(start.governance_pages)?,
        scalar(start.governance_bytes)?,
        start.governance_digest.to_vec(),
    ])
}
