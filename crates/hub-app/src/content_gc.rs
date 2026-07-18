use hub_core::ids::{CiphertextBlobHash, ContentId};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{ContentPin, FilesystemBlobStore};
use hub_store::{ContentGcClaim, ContentGcClaimToken};

use crate::HubApp;

const MAX_CONTENT_GC_RECOVERY_BATCH: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentGcReport {
    pub content_id: ContentId,
    pub hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    pub recovered_claim: bool,
}

#[derive(Debug)]
pub struct ContentGcRecoveryReport {
    pub completed: Vec<ContentGcReport>,
    pub failures: Vec<ContentGcRecoveryFailure>,
}

#[derive(Debug)]
pub struct ContentGcRecoveryFailure {
    pub content_id: ContentId,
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
    let _operation = app.content_blob_operations.lock().await;
    let claims = app.store().content_gc().list_claims()?;
    let cursor = *app
        .content_gc_recovery_cursor
        .lock()
        .map_err(|_| ContentGcError::StateUnavailable)?;
    let claims = recovery_claim_batch(claims, cursor);
    let mut report = ContentGcRecoveryReport {
        completed: Vec::with_capacity(claims.len()),
        failures: Vec::new(),
    };
    let mut last_attempted = None;
    for claim in claims {
        let content_id = claim.content_id;
        last_attempted = Some(content_id);
        match execute_claim(app, blobs, claim, now_ms, true).await {
            Ok(completed) => report.completed.push(completed),
            Err(error) => {
                let terminal = error.is_terminal();
                report
                    .failures
                    .push(ContentGcRecoveryFailure { content_id, error });
                if terminal {
                    break;
                }
            }
        }
    }
    if let Some(content_id) = last_attempted {
        *app.content_gc_recovery_cursor
            .lock()
            .map_err(|_| ContentGcError::StateUnavailable)? = Some(content_id);
    }
    Ok(report)
}

fn recovery_claim_batch(
    mut claims: Vec<ContentGcClaim>,
    cursor: Option<ContentId>,
) -> Vec<ContentGcClaim> {
    if let Some(cursor) = cursor
        && let Some(index) = claims.iter().position(|claim| claim.content_id == cursor)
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
    token: ContentGcClaimToken,
) -> Result<Option<ContentGcReport>, ContentGcError> {
    let _operation = app.content_blob_operations.lock().await;
    app.store().content_gc().refresh_eligibility(now_ms)?;
    let Some(candidate) = app
        .store()
        .content_gc()
        .candidates(now_ms, 1)?
        .into_iter()
        .next()
    else {
        return Ok(None);
    };
    let claim = app.store().content_gc().claim(
        candidate.content_id,
        candidate.record_revision,
        token,
        now_ms,
    )?;
    execute_claim(app, blobs, claim, now_ms, false)
        .await
        .map(Some)
}

async fn execute_claim(
    app: &HubApp,
    blobs: &FilesystemBlobStore,
    claim: ContentGcClaim,
    now_ms: u64,
    recovered_claim: bool,
) -> Result<ContentGcReport, ContentGcError> {
    let collection = blobs
        .collect_exact_content_pin(ContentPin {
            content_id: claim.content_id,
            hash: claim.hash,
        })
        .await?;
    app.store().content_gc().complete_claim(
        claim.content_id,
        claim.token,
        now_ms.max(claim.claimed_at_ms),
    )?;
    drop(collection);
    Ok(ContentGcReport {
        content_id: claim.content_id,
        hash: claim.hash,
        ciphertext_bytes: claim.ciphertext_bytes,
        recovered_claim,
    })
}

fn random_claim_token() -> Result<ContentGcClaimToken, hub_crypto::EntropyError> {
    let mut bytes = [0_u8; 16];
    OsEntropy.fill(&mut bytes)?;
    if bytes == [0; 16] {
        bytes[15] = 1;
    }
    Ok(ContentGcClaimToken::from_bytes(bytes))
}

#[derive(Debug, thiserror::Error)]
pub enum ContentGcError {
    #[error(transparent)]
    BlobStore(#[from] hub_net::BlobStoreError),
    #[error(transparent)]
    ContentPin(#[from] hub_store::ContentPinStoreError),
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
                    | hub_net::BlobStoreError::GcTargetStillPresent
            )
        )
    }
}

#[cfg(test)]
mod tests;
