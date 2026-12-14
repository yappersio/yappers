//! Latest authority acquisition and pinned data evidence share exact record framing and one reducer.

use hub_core::wire::Ed25519PublicKey;
use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    hub_card::HubCard,
    ids::AccountId,
    mailbox::{
        authority::{AccountAuthorityStart, AuthorityLocator},
        ids::StoreId,
        record_stream::{RecordFramingError, RecordStreamError, read_authority_stream},
        records::{RecordHead, RecordKind},
    },
    manifest::DeviceManifest,
};
use hub_crypto::mailbox::{
    PersistentDomain, RecordPageContext, open_authority_page, record_digest,
    verify_account_authority_start, verify_account_card_for_current_manifest, verify_persistent,
};
use hub_viewbase::ValidatedMailboxAuthority;

pub(crate) mod current;
pub use current::AuthorityPublishError;
pub(crate) mod frozen;
mod publish;
pub(crate) mod publish_stream;
pub(crate) mod reader;
pub(crate) use publish::prepare_retained_authority_publication;
pub use publish::{
    AuthorityPublication, PreparedAuthorityPublication, prepare_authority_publication,
};

/// Complete record verification failed; exact encrypted staging remains caller-owned.
#[derive(Debug, thiserror::Error)]
pub enum AuthorityError {
    /// Canonical data is malformed or unsupported.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// Framing or provisional page decoding failed.
    #[error(transparent)]
    Stream(#[from] RecordStreamError<CanonicalWireError>),
    /// Cryptographic identity, binding or signature failed.
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    /// Shared complete-governance validation failed.
    #[error(transparent)]
    Governance(#[from] hub_viewbase::MailboxAuthorityError),
    /// Local bounded repository staging or CAS failed.
    #[error(transparent)]
    Repository(#[from] hub_store::mailbox::MailboxError),
    /// Local staging/record bound was exceeded.
    #[error("authority record exceeds a bounded acquisition allowance")]
    Capacity,
    /// Requested source, head, publisher or current membership differs.
    #[error("authority record does not match the requested current source")]
    Binding,
}
impl AuthorityError {
    /// Future semantics require retaining signed ciphertext for a later format level.
    pub fn is_unknown(&self) -> bool {
        matches!(
            self,
            Self::Canonical(CanonicalWireError::Unknown(_))
                | Self::Repository(hub_store::mailbox::MailboxError::Canonical(
                    CanonicalWireError::Unknown(_)
                ))
                | Self::Repository(hub_store::mailbox::MailboxError::Unsupported(_))
                | Self::Crypto(hub_crypto::CryptoError::UnsupportedMailboxBody)
                | Self::Governance(hub_viewbase::MailboxAuthorityError::Canonical(
                    CanonicalWireError::Unknown(_)
                ))
                | Self::Stream(RecordStreamError::Stage(CanonicalWireError::Unknown(_)))
                | Self::Stream(RecordStreamError::Framing(RecordFramingError::Canonical(
                    CanonicalWireError::Unknown(_)
                )))
                | Self::Stream(RecordStreamError::Framing(RecordFramingError::Child(
                    hub_core::codec::CanonicalChildIoError::Canonical(CanonicalWireError::Unknown(
                        _
                    ))
                )))
        )
    }
}
/// Current membership obtained only from a latest-mode record acquisition.
pub struct LatestAuthority {
    start: AccountAuthorityStart,
    witness: ValidatedMailboxAuthority,
}
impl LatestAuthority {
    /// Complete verified account state, suitable for union before first-contact control installation.
    pub fn authority(&self) -> &ValidatedMailboxAuthority {
        &self.witness
    }
    /// Exact signed prefix retained for publication/recovery evidence.
    pub fn start(&self) -> &AccountAuthorityStart {
        &self.start
    }
    /// Transfers the closed witness to the repository's CAS union preparation.
    pub fn into_authority(self) -> ValidatedMailboxAuthority {
        self.witness
    }
}
/// Opens a latest record supplied by the pinned service path; pinned old locators are refused.
/// The caller must issue RecordGet.record_id=None and retain its exact staged ciphertext on error.
pub fn open_latest_authority(
    account: AccountId,
    locator: &AuthorityLocator,
    store: StoreId,
    head: &RecordHead,
    pages: &[Vec<u8>],
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<LatestAuthority, AuthorityError> {
    let locator: AuthorityLocator = decode_canonical_body(&encode_canonical_body(locator)?)?;
    if !locator.is_latest() {
        return Err(AuthorityError::Binding);
    }
    if usize::try_from(head.page_count).ok() != Some(pages.len()) {
        return Err(AuthorityError::Binding);
    }
    let (start, witness) = open_record(
        account,
        &locator,
        store,
        head,
        |index| {
            pages
                .get(usize::try_from(index).map_err(|_| AuthorityError::Capacity)?)
                .cloned()
                .ok_or(AuthorityError::Binding)
        },
        pins,
    )?;
    Ok(LatestAuthority { start, witness })
}
/// Validates a staged latest candidate and installs its authority union under the repository CAS.
/// Unknown leaves the encrypted job intact and suppresses same-format hot retries.
#[cfg(test)]
pub fn install_latest_staged(
    store: &hub_store::Store,
    account: AccountId,
    job: [u8; 16],
    locator: &AuthorityLocator,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<ValidatedMailboxAuthority, AuthorityError> {
    let latest = read_latest_staged(store, account, job, locator, pins)?;
    let prepared = store
        .mailbox()
        .prepare_control_authority(account, latest.into_authority())?;
    let union = prepared.authority().clone();
    store.mailbox().install_control_authority(prepared)?;
    Ok(union)
}
/// Verifies a latest staged candidate without installing it, for an atomic control/ticket commit.
pub fn read_latest_staged(
    store: &hub_store::Store,
    account: AccountId,
    job: [u8; 16],
    locator: &AuthorityLocator,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<LatestAuthority, AuthorityError> {
    let progress = store
        .mailbox()
        .record_progress(account, job)?
        .ok_or(AuthorityError::Binding)?;
    if !progress.complete() || !progress.row().latest || !locator.is_latest() {
        return Err(AuthorityError::Binding);
    }
    let result = open_record(
        progress.row().peer,
        locator,
        progress.row().store,
        &progress.row().head.decode()?,
        |index| Ok(store.mailbox().staged_record_page(account, job, index)?),
        pins,
    )
    .map(|(start, witness)| LatestAuthority { start, witness });
    match result {
        Ok(value) => Ok(value),
        Err(error) => {
            if error.is_unknown() {
                store.mailbox().retain_record_unknown(account, job)?;
            }
            Err(error)
        }
    }
}

fn open_record(
    account: AccountId,
    locator: &AuthorityLocator,
    store: StoreId,
    head: &RecordHead,
    source: impl FnMut(u32) -> Result<Vec<u8>, AuthorityError>,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<(AccountAuthorityStart, ValidatedMailboxAuthority), AuthorityError> {
    let head: RecordHead = decode_canonical_body(&encode_canonical_body(head)?)?;
    if head.kind != RecordKind::ACCOUNT_AUTHORITY
        || head.total_bytes > 65 * 1024 * 1024
        || head.page_count > 1024
    {
        return Err(AuthorityError::Capacity);
    }
    let route = locator
        .routes
        .as_slice()
        .iter()
        .map(|v| v.decode())
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .find(|route| {
            route
                .store
                .decode()
                .is_ok_and(|intro| intro.store_id == store)
        })
        .ok_or(AuthorityError::Binding)?;
    let introduction = route.store.decode()?;
    let pin = pins(store).ok_or(AuthorityError::Binding)?;
    if pin.as_bytes() != &introduction.service_key {
        return Err(AuthorityError::Binding);
    }
    verify_persistent(
        pin,
        PersistentDomain::StoreIntroduction,
        &[],
        &introduction.unsigned_bytes()?,
        introduction.signature,
    )?;
    let mut reader = reader::RecordReader::new(head.clone(), source, |index, page| {
        Ok(open_authority_page(
            &locator.seal_key,
            &RecordPageContext {
                store,
                record_id: &head.record_id,
                index,
                count: head.page_count,
                plaintext_hash: &head.plaintext_hash,
            },
            page,
        )?)
    });
    let result = validate_stream(account, &mut reader);
    let (start, witness) = reader.finish(result)?;
    if !locator.is_latest()
        && (route.record_id != head.record_id
            || locator.revision != start.revision
            || locator.plaintext_hash != head.plaintext_hash
            || locator.manifest_id
                != witness
                    .manifest()
                    .map_err(|_| AuthorityError::Binding)?
                    .manifest_id
                    .into_bytes())
    {
        return Err(AuthorityError::Binding);
    }
    Ok((start, witness))
}

fn validate_stream(
    account: AccountId,
    reader: &mut impl std::io::Read,
) -> Result<(AccountAuthorityStart, ValidatedMailboxAuthority), AuthorityError> {
    let mut operations = Vec::new();
    let start = read_authority_stream(reader, |page| {
        for operation in page.decode()?.operations.as_slice() {
            operations.push(operation.decode()?);
        }
        Ok::<_, CanonicalWireError>(())
    })?;
    validate_snapshot(account, start, operations)
}
fn validate_snapshot(
    account: AccountId,
    start: AccountAuthorityStart,
    operations: Vec<hub_core::governance::GovernanceEnvelope>,
) -> Result<(AccountAuthorityStart, ValidatedMailboxAuthority), AuthorityError> {
    verify_account_authority_start(account, &start)?;
    let manifest: DeviceManifest = decode_canonical_body(start.manifest.as_slice())?;
    if start.revision != u64::from(manifest.id_body.generation) {
        return Err(AuthorityError::Binding);
    }
    let card: HubCard = decode_canonical_body(start.card.as_slice())?;
    let witness =
        ValidatedMailboxAuthority::validate(account, operations)?.with_manifest(manifest)?;
    let manifest = witness.manifest().map_err(|_| AuthorityError::Binding)?;
    verify_account_card_for_current_manifest(&card, manifest)?;
    let publisher = start.publisher.decode()?;
    if !manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|device| {
            device.device_id == publisher.device_id
                && device.device_generation == publisher.device_generation
                && device.signing_public_key.as_bytes() == &publisher.signing_key
                && device.encryption_public_key.as_bytes() == &publisher.encryption_key
        })
        || witness.known_revoked(publisher.device_id, publisher.device_generation)
    {
        return Err(AuthorityError::Binding);
    }
    Ok((start, witness))
}

#[cfg(test)]
mod tests;
