use std::collections::BTreeSet;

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

/// What one collection pass ([`collect_content_gc_pass`]) collected, and the
/// error it stopped at, or else the first one it gave way to, if any.
#[derive(Debug)]
pub struct ContentGcPassReport {
    pub completed: Vec<ContentGcReport>,
    pub stopped: Option<ContentGcError>,
}

pub async fn collect_next_content_gc(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    now_ms: u64,
) -> Result<Option<ContentGcReport>, ContentGcError> {
    let token = random_claim_token()?;
    collect_next_content_gc_with_token(app, blobs, now_ms, token).await
}

/// One collection pass (BE-02): refreshes eligibility once, then collects up to
/// `limit` blobs, the earliest collectable first, each under its own hold of the
/// physical blob barrier so content operations run between them. A blob whose
/// own pins conflict is skipped for the rest of the pass; any other error stops
/// it. Every store read and write runs off the async worker
/// ([`crate::run_store_work`]) and reads only the rows it concerns.
pub async fn collect_content_gc_pass(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    now_ms: u64,
    limit: usize,
) -> ContentGcPassReport {
    let mut report = ContentGcPassReport {
        completed: Vec::new(),
        stopped: None,
    };
    {
        let _operation = app.acquire_physical_blob_operation().await;
        if let Err(error) =
            crate::run_store_work(|| app.store().content_gc().refresh_eligibility(now_ms))
        {
            report.stopped = Some(error.into());
            return report;
        }
    }
    // A blob whose own pins changed under the collection is skipped for the rest of the pass,
    // so the next candidate is still collected; the next pass tries it again. Content in use
    // holds the whole store, so it still stops the pass.
    let mut skipped = BTreeSet::new();
    for _ in 0..limit {
        let collected = match random_claim_token() {
            Ok(token) => collect_one(app, blobs, now_ms, token, &skipped).await,
            Err(error) => Err((None, error.into())),
        };
        match collected {
            Ok(Some(collected)) => report.completed.push(collected),
            Ok(None) => break,
            Err((Some(key), error)) if error.concerns_one_blob() => {
                skipped.insert(key);
                report.stopped.get_or_insert(error);
            }
            Err((_, error)) => {
                report.stopped = Some(error);
                break;
            }
        }
    }
    report
}

pub async fn recover_content_gc_claims(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    now_ms: u64,
) -> Result<ContentGcRecoveryReport, ContentGcError> {
    let _operation = app.acquire_physical_blob_operation().await;
    let claims = crate::run_store_work(|| {
        app.store()
            .physical_blobs()
            .claims(hub_store::MAX_PHYSICAL_BLOB_CLAIMS_PAGE)
    })?;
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
    {
        let _operation = app.acquire_physical_blob_operation().await;
        crate::run_store_work(|| app.store().content_gc().refresh_eligibility(now_ms))?;
    }
    collect_one(app, blobs, now_ms, token, &BTreeSet::new())
        .await
        .map_err(|(_, error)| error)
}

/// Claims and collects the earliest collectable blob not in `skipped`, under
/// one hold of the physical blob barrier: the claim revalidates the
/// candidate's revision, owners and leases in its own write, so nothing changed
/// between selection and claim goes. An error names the blob it concerns, when
/// one was selected.
async fn collect_one(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    now_ms: u64,
    token: PhysicalBlobGcClaimToken,
    skipped: &BTreeSet<PhysicalBlobKey>,
) -> Result<Option<ContentGcReport>, (Option<PhysicalBlobKey>, ContentGcError)> {
    let _operation = app.acquire_physical_blob_operation().await;
    let Some(candidate) = crate::run_store_work(|| {
        app.store().physical_blobs().candidates(
            now_ms,
            (1 + skipped.len()).min(hub_store::MAX_PHYSICAL_BLOB_GC_CANDIDATES),
        )
    })
    .map_err(|error| (None, error.into()))?
    .into_iter()
    .find(|candidate| !skipped.contains(&candidate.key)) else {
        return Ok(None);
    };
    let key = candidate.key;
    claim_and_collect(app, blobs, now_ms, token, candidate)
        .await
        .map(Some)
        .map_err(|error| (Some(key), error))
}

async fn claim_and_collect(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    now_ms: u64,
    token: PhysicalBlobGcClaimToken,
    candidate: hub_store::PhysicalBlobRecord,
) -> Result<ContentGcReport, ContentGcError> {
    let target = PhysicalBlobHash::from_bytes(*candidate.key.as_bytes());
    let expected_tags = blobs
        .physical_pins_for_hash(target)
        .await?
        .into_iter()
        .map(store_tag)
        .collect();
    let (claim, _) = crate::run_store_work(|| {
        app.store().content_gc().claim_physical_blob(
            candidate.key,
            candidate.exact_bytes,
            candidate.revision,
            token,
            expected_tags,
            now_ms,
        )
    })?;
    execute_claim(app, blobs, claim, now_ms, false).await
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
            crate::run_store_work(|| {
                app.store()
                    .physical_blobs()
                    .release_claim(claim.key, claim.token)
            })?;
            return Err(error.into());
        }
        Err(error) => return Err(error.into()),
    };
    crate::run_store_work(|| {
        app.store().content_gc().complete_physical_claim(
            claim.key,
            claim.token,
            now_ms.max(claim.claimed_at_ms),
        )
    })?;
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

    /// Whether the collection refused for its one blob alone -- the blob's pins
    /// changed or were incomplete, or it was still present -- so another blob
    /// may still be collected in the same pass.
    #[must_use]
    pub const fn concerns_one_blob(&self) -> bool {
        matches!(
            self,
            Self::BlobStore(
                hub_net::BlobStoreError::ContentPinChanged(_)
                    | hub_net::BlobStoreError::PhysicalPinSetIncomplete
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
