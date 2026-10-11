use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{FilesystemBlobStore, PhysicalBlobHash, PhysicalBlobPin};
use hub_store::{PhysicalBlobGcClaim, PhysicalBlobGcClaimToken, PhysicalBlobKey, PhysicalBlobTag};

use crate::HubApp;

const MAX_CONTENT_GC_RECOVERY_BATCH: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentGcReport {
    pub key: PhysicalBlobKey,
    pub exact_bytes: u64,
    pub expected_tags: Vec<PhysicalBlobTag>,
    pub recovered_claim: bool,
}

#[derive(Debug)]
pub struct ContentGcRecoveryReport {
    pub completed: Vec<ContentGcReport>,
    pub failures: Vec<ContentGcRecoveryFailure>,
}

#[derive(Debug)]
pub struct ContentGcRecoveryFailure {
    pub key: PhysicalBlobKey,
    pub error: ContentGcError,
}

pub async fn collect_next_content_gc(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    now_ms: u64,
) -> Result<Option<ContentGcReport>, ContentGcError> {
    let token = random_claim_token()?;
    collect_next_content_gc_with_token(app, blobs, now_ms, token).await
}

pub async fn recover_content_gc_claims(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    now_ms: u64,
) -> Result<ContentGcRecoveryReport, ContentGcError> {
    let _operation = app.acquire_physical_blob_operation().await;
    let claims = app
        .store()
        .physical_blobs()
        .claims(hub_store::MAX_PHYSICAL_BLOB_CLAIMS_PAGE)?;
    let cursor = *app
        .physical_gc_recovery_cursor
        .lock()
        .map_err(|_| ContentGcError::StateUnavailable)?;
    let claims = recovery_claim_batch(claims, cursor);
    let mut report = ContentGcRecoveryReport {
        completed: Vec::with_capacity(claims.len()),
        failures: Vec::new(),
    };
    let mut last_attempted = None;
    for claim in claims {
        let key = claim.key;
        last_attempted = Some(key);
        match execute_claim(app, blobs, claim, now_ms, true).await {
            Ok(completed) => report.completed.push(completed),
            Err(error) => {
                // Content in use now is in use for the rest of this batch too:
                // stop rather than hold the blob barrier through every wait.
                let stop = error.is_terminal() || error.is_deferred_by_use();
                report
                    .failures
                    .push(ContentGcRecoveryFailure { key, error });
                if stop {
                    break;
                }
            }
        }
    }
    if let Some(key) = last_attempted {
        *app.physical_gc_recovery_cursor
            .lock()
            .map_err(|_| ContentGcError::StateUnavailable)? = Some(key);
    }
    Ok(report)
}

fn recovery_claim_batch(
    mut claims: Vec<PhysicalBlobGcClaim>,
    cursor: Option<PhysicalBlobKey>,
) -> Vec<PhysicalBlobGcClaim> {
    if let Some(cursor) = cursor
        && let Some(index) = claims.iter().position(|claim| claim.key == cursor)
    {
        let start = (index + 1) % claims.len();
        claims.rotate_left(start);
    }
    claims.truncate(MAX_CONTENT_GC_RECOVERY_BATCH);
    claims
}

async fn collect_next_content_gc_with_token(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    now_ms: u64,
    token: PhysicalBlobGcClaimToken,
) -> Result<Option<ContentGcReport>, ContentGcError> {
    let _operation = app.acquire_physical_blob_operation().await;
    app.store().content_gc().refresh_eligibility(now_ms)?;
    let Some(candidate) = app
        .store()
        .physical_blobs()
        .candidates(now_ms, 1)?
        .into_iter()
        .next()
    else {
        return Ok(None);
    };
    let target = PhysicalBlobHash::from_bytes(*candidate.key.as_bytes());
    let expected_tags = blobs
        .physical_pins_for_hash(target)
        .await?
        .into_iter()
        .map(store_tag)
        .collect();
    let (claim, _) = app.store().content_gc().claim_physical_blob(
        candidate.key,
        candidate.exact_bytes,
        candidate.revision,
        token,
        expected_tags,
        now_ms,
    )?;
    execute_claim(app, blobs, claim, now_ms, false)
        .await
        .map(Some)
}

async fn execute_claim(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    claim: PhysicalBlobGcClaim,
    now_ms: u64,
    recovered_claim: bool,
) -> Result<ContentGcReport, ContentGcError> {
    let expected_pins = claim.expected_tags.iter().copied().map(net_pin).collect();
    let collection = match blobs
        .collect_exact_physical_blob(
            PhysicalBlobHash::from_bytes(*claim.key.as_bytes()),
            expected_pins,
        )
        .await
    {
        Ok(collection) => collection,
        Err(error) if error.is_physical_gc_preflight_conflict() => {
            app.store()
                .physical_blobs()
                .release_claim(claim.key, claim.token)?;
            return Err(error.into());
        }
        Err(error) => return Err(error.into()),
    };
    app.store().content_gc().complete_physical_claim(
        claim.key,
        claim.token,
        now_ms.max(claim.claimed_at_ms),
    )?;
    drop(collection);
    Ok(ContentGcReport {
        key: claim.key,
        exact_bytes: claim.exact_bytes,
        expected_tags: claim.expected_tags,
        recovered_claim,
    })
}

fn store_tag(pin: PhysicalBlobPin) -> PhysicalBlobTag {
    match pin {
        PhysicalBlobPin::Content(content_id) => PhysicalBlobTag::Content(content_id),
        // ADR 0055 plan slice S23b2: a scoped attachment's own owner row is
        // added directly by its authoring use case
        // (`hub_app::scoped_room::attachment_authoring`), never through this
        // generic GC-candidate reconciliation path, so this arm is not
        // reachable today -- kept so this exhaustive match stays total over
        // `PhysicalBlobPin` rather than silently excluding the new variant.
        PhysicalBlobPin::ScopedAttachment(content_id) => {
            PhysicalBlobTag::ScopedAttachment(content_id)
        }
    }
}

fn net_pin(tag: PhysicalBlobTag) -> PhysicalBlobPin {
    match tag {
        PhysicalBlobTag::Content(content_id) => PhysicalBlobPin::Content(content_id),
        PhysicalBlobTag::ScopedAttachment(content_id) => {
            PhysicalBlobPin::ScopedAttachment(content_id)
        }
    }
}

fn random_claim_token() -> Result<PhysicalBlobGcClaimToken, hub_crypto::EntropyError> {
    let mut bytes = [0_u8; 16];
    OsEntropy.fill(&mut bytes)?;
    if bytes == [0; 16] {
        bytes[15] = 1;
    }
    Ok(PhysicalBlobGcClaimToken::from_bytes(bytes))
}

#[derive(Debug, thiserror::Error)]
pub enum ContentGcError {
    #[error(transparent)]
    BlobStore(#[from] hub_net::BlobStoreError),
    #[error(transparent)]
    ContentPin(#[from] hub_store::ContentPinStoreError),
    #[error(transparent)]
    PhysicalBlob(#[from] hub_store::PhysicalBlobStoreError),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error("content GC state unavailable")]
    StateUnavailable,
}

impl ContentGcError {
    #[must_use]
    pub fn is_terminal(&self) -> bool {
        !matches!(
            self,
            Self::BlobStore(
                hub_net::BlobStoreError::ContentPinChanged(_)
                    | hub_net::BlobStoreError::PhysicalPinSetIncomplete
                    | hub_net::BlobStoreError::GcBusy
                    | hub_net::BlobStoreError::GcContentInUse
                    | hub_net::BlobStoreError::GcTargetStillPresent
            )
        )
    }

    /// Whether the collection only gave way to content still in use (a serve,
    /// an open file, a transfer): deferred to a later pass, not a fault.
    #[must_use]
    pub const fn is_deferred_by_use(&self) -> bool {
        matches!(
            self,
            Self::BlobStore(hub_net::BlobStoreError::GcContentInUse)
        )
    }
}

#[cfg(test)]
mod tests;
