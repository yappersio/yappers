//! The account-backup exchange over `ALPN_ACCOUNT_BACKUP`: one request and one response per
//! connection, a file following either as chunk frames. A friend's MEET and OFFER are served
//! only to an endpoint of that accepted, unblocked friend; RETRIEVE only for the owner's root,
//! and RELINK, signed the same way, only while the owner is this account's accepted, unblocked
//! friend: it answers with this account's friend invite, so a device the owner restored can
//! ask it for a re-sync (`crate::friend_resync`).
use std::{fmt, sync::Arc, time::Duration};

use hub_core::{
    account_backup::MAX_ACCOUNT_BACKUP_BYTES,
    account_backup_buddy::{
        BACKUP_FILE_CHUNK_BYTES, BackupBuddyRequest, BackupBuddyResponse, BackupFileChunk,
        BackupHeldCopy, BackupRetrieveUnsigned, BackupTrustUnsigned, MAX_RELINK_INVITE_BYTES,
        SignedBackupTrust, backup_file_chunks, backup_possession_proof,
    },
    bounded::BoundedBytes,
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    friend_invite::FriendInvite,
    ids::{AccountId, IrohEndpointId},
    mailbox::request::FriendDiscovery,
    space_recovery::SpaceRecoveryDirectory,
    wire::{BackupBuddyOutcome, BackupBuddyRequestKind, WireVersion},
};
#[cfg(test)]
use hub_crypto::account_backup::verify_account_backup;
use hub_crypto::{
    EntropySource, OsEntropy, RootSigningKey, RootVaultSession,
    account_backup::verify_backup_retrieve,
};
use hub_net::{
    HubBiStream, HubConnection, HubDialer, HubProtocol, HubProtocolHandler, IrohEndpoint,
    IrohEndpointAddr, ProtocolAcceptError, read_wire_body, write_wire_body,
};
use hub_store::{BackupHolderCheck, BackupTrustStanding, HeldBackupMeta, RestoreCopyKey};
use tokio_util::sync::CancellationToken;

use crate::HubApp;

const CONTROL_TIMEOUT: Duration = Duration::from_secs(10);
const CHUNK_TIMEOUT: Duration = Duration::from_secs(20);
/// The longest one exchange carrying the largest backup takes: its control frames, and every
/// chunk at its own deadline. Each chunk still has its own [`CHUNK_TIMEOUT`], so a stalled peer
/// is dropped long before this.
pub(crate) const FILE_EXCHANGE_TIMEOUT: Duration = Duration::from_secs(
    4 * CONTROL_TIMEOUT.as_secs()
        + hub_core::account_backup_buddy::MAX_BACKUP_FILE_CHUNKS as u64 * CHUNK_TIMEOUT.as_secs(),
);

#[derive(Debug, thiserror::Error)]
pub(crate) enum BackupExchangeError {
    #[error(transparent)]
    Frame(#[from] hub_net::FrameIoError),
    #[error(transparent)]
    Connect(#[from] hub_net::HubConnectError),
    #[error(transparent)]
    Stream(#[from] hub_net::HubStreamError),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error("backup exchange peer is not authorized")]
    Unauthorized,
    #[error("backup exchange message is invalid")]
    Invalid,
    #[error("backup exchange state is unavailable")]
    State,
    #[error("no device of the backup buddy answered")]
    Unreachable,
    /// Every device of the buddy that was dialed refused backup buddies with a
    /// confirmed refusal (D7, `PeerLacksProtocol`): it needs to update, and
    /// dials of the soonest stay blocked for `retry_after`.
    #[error("the backup buddy needs to update")]
    PeerLacksProtocol { retry_after: std::time::Duration },
}

impl BackupExchangeError {
    /// Whether only an older or incompatible build fails this way: an answer this build cannot
    /// read or that does not fit the ask, or a confirmed refusal of the protocol. Asking the
    /// same device again would not change it.
    pub(crate) fn is_from_older_build(&self) -> bool {
        matches!(
            self,
            Self::Invalid
                | Self::Frame(
                    hub_net::FrameIoError::Canonical(_)
                        | hub_net::FrameIoError::Frame(_)
                        | hub_net::FrameIoError::UnexpectedMessageType { .. }
                )
        ) || self.refusal_block().is_some()
    }

    /// How long a confirmed refusal of the protocol blocks dials of the device.
    fn refusal_block(&self) -> Option<std::time::Duration> {
        match self {
            Self::Connect(error) => error.peer_lacks_protocol()?.retry_after(),
            _ => None,
        }
    }
}

/// What one meeting with a buddy established.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MeetOutcome {
    /// The buddy proved it holds this account's newest backup.
    Verified,
    /// Statements were exchanged; there is no mutual trust or no backup to hand out.
    Exchanged,
    /// The buddy refused the newest backup or failed the challenge after receiving it.
    Refused,
    /// The buddy's disk is full: it keeps its last copy, and the owner offers again later.
    HolderFull,
}

pub(crate) struct BackupBuddyHandler {
    app: Arc<HubApp>,
    local: AccountId,
    local_endpoint: IrohEndpointId,
    /// Signs this account's friend invite for a RELINK.
    device: Arc<hub_crypto::DeviceKeyBundle>,
}

impl fmt::Debug for BackupBuddyHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BackupBuddyHandler")
            .field("alpn", &hub_core::ALPN_ACCOUNT_BACKUP)
            .finish_non_exhaustive()
    }
}

impl BackupBuddyHandler {
    pub(crate) fn new(
        app: Arc<HubApp>,
        local: AccountId,
        local_endpoint: IrohEndpointId,
        device: Arc<hub_crypto::DeviceKeyBundle>,
    ) -> Self {
        Self {
            app,
            local,
            local_endpoint,
            device,
        }
    }

    async fn serve(&self, connection: HubConnection) -> Result<(), BackupExchangeError> {
        let remote = IrohEndpointId::from_bytes(*connection.remote_id().as_bytes());
        // A connection that opens no stream frees its place within the control deadline.
        let mut stream = tokio::time::timeout(CONTROL_TIMEOUT, connection.accept_bi())
            .await
            .map_err(|_| hub_net::FrameIoError::ReadTimeout)??;
        let request: BackupBuddyRequest =
            read_wire_body(stream.recv_mut(), CONTROL_TIMEOUT).await?;
        let (local, local_endpoint) = (self.local, self.local_endpoint);
        // TH-34: the requester's standing is judged from the authenticated endpoint and the
        // small request alone, before a byte of any file is read. Store reads run off the
        // networking task, each within the protocol's work permits (LOW-5, TH-32), none held
        // while the requester's bytes are awaited.
        let app = Arc::clone(&self.app);
        let asked = request.clone();
        let work = self.admit_work().await?;
        let admitted = tokio::task::spawn_blocking(move || {
            let _work = work;
            admit(&app, local, local_endpoint, remote, &asked, now_ms())
        })
        .await
        .map_err(|_| BackupExchangeError::State)??;
        // The policy can change while a stream waits. Never hold a policy
        // permit over the network. Revocations and sibling recovery stay live.
        let transfer = match &admitted {
            Admitted::Retrieve { owner } if *owner != local => active_transfer(&self.app)?,
            Admitted::Friend { transfer, .. } => transfer.clone(),
            _ => CancellationToken::new(),
        };
        let send = async {
            let file = match request.file_len {
                0 => None,
                length => Some(read_file(&mut stream, length).await?),
            };
            stream.require_request_end(CONTROL_TIMEOUT).await?;
            let app = Arc::clone(&self.app);
            let device = Arc::clone(&self.device);
            let work = self.admit_work().await?;
            // The possession hash runs off the networking task too.
            let (response, files) = tokio::task::spawn_blocking(move || {
                let _work = work;
                answer(&app, &device, local, admitted, request, file, now_ms())
            })
            .await
            .map_err(|_| BackupExchangeError::State)??;
            let authorize = || {
                if transfer.is_cancelled() {
                    return Err(BackupExchangeError::Unauthorized);
                }
                Ok(())
            };
            authorize()?;
            write_wire_body(stream.send_mut(), &response, CONTROL_TIMEOUT).await?;
            for file in files {
                write_file_checked(&mut stream, &file, authorize).await?;
            }
            stream.finish_response(CONTROL_TIMEOUT).await?;
            Ok(())
        };
        tokio::select! {
            biased;
            () = transfer.cancelled() => Err(BackupExchangeError::Unauthorized),
            result = send => result,
        }
    }

    /// One of the protocol's work permits (`crate::responder_work`).
    async fn admit_work(&self) -> Result<tokio::sync::OwnedSemaphorePermit, BackupExchangeError> {
        self.app
            .responder_work
            .admit(crate::responder_work::ResponderProtocol::AccountBackup)
            .await
            .ok_or(BackupExchangeError::State)
    }
}

impl HubProtocolHandler for BackupBuddyHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        self.serve(connection)
            .await
            .map_err(ProtocolAcceptError::from_err)
    }
}

/// A response and the files that follow it, in the order the response names them.
type Answer = (BackupBuddyResponse, Vec<Vec<u8>>);

/// Who a request comes from, as [`admit`] judged it before any file was read.
enum Admitted {
    /// A RETRIEVE the owner's root signed for this claimant and holder.
    Retrieve { owner: AccountId },
    /// A RELINK the owner's root signed for this claimant and holder.
    Relink { owner: AccountId },
    /// A SPACES ask the owner's root signed for this claimant and holder (rank 35).
    Spaces { owner: AccountId },
    /// A MEET or OFFER from a device of `requester`, an accepted and unblocked friend, whose
    /// trust statement is recorded; `standing` is the trust between the two accounts after it.
    Friend {
        requester: AccountId,
        standing: Box<BackupTrustStanding>,
        transfer: CancellationToken,
    },
    /// A MEET or OFFER whose trust statement is older than the holder's; the reply names the
    /// sequence the holder has so the owner can re-sign above it.
    Stale {
        requester: AccountId,
        held_sequence: u64,
    },
}

/// TH-34: judges `request` from the authenticated `remote` endpoint and the request alone:
/// a RETRIEVE must carry the owner root's signature for this claimant and this holder; a MEET
/// or OFFER must come from a device of an accepted, unblocked friend whose trust statement
/// names this account, and an OFFER, the one request a file follows, needs trust both ways.
/// Anything else is refused before a byte of the file is read.
fn admit(
    app: &HubApp,
    local: AccountId,
    local_endpoint: IrohEndpointId,
    remote: IrohEndpointId,
    request: &BackupBuddyRequest,
    now_ms: u64,
) -> Result<Admitted, BackupExchangeError> {
    if matches!(
        request.kind,
        BackupBuddyRequestKind::RETRIEVE
            | BackupBuddyRequestKind::RELINK
            | BackupBuddyRequestKind::SPACES
    ) {
        let retrieve = request
            .retrieve
            .as_ref()
            .ok_or(BackupExchangeError::Invalid)?;
        verify_backup_retrieve(retrieve, remote, local_endpoint, now_ms)
            .map_err(|_| BackupExchangeError::Unauthorized)?;
        let keep = hub_core::account_backup_buddy::BACKUP_RETRIEVE_WINDOW_MS
            + hub_core::limits::ALLOWED_CLOCK_SKEW_MS * 2;
        if !hub_crypto::replay::consume_signed_request(
            retrieve.unsigned.owner,
            *retrieve.root_signature.as_bytes(),
            now_ms,
            keep,
        ) {
            return Err(BackupExchangeError::Unauthorized);
        }
        let owner = retrieve.unsigned.owner;
        return Ok(match request.kind {
            BackupBuddyRequestKind::RELINK => Admitted::Relink { owner },
            BackupBuddyRequestKind::SPACES => Admitted::Spaces { owner },
            _ => Admitted::Retrieve { owner },
        });
    }
    let trust = request.trust.as_ref().ok_or(BackupExchangeError::Invalid)?;
    let requester = trust.unsigned.grantor;
    if trust.unsigned.grantee != local {
        return Err(BackupExchangeError::Invalid);
    }
    crate::profile_photo::authorize(app, local, local_endpoint, requester, remote)
        .map_err(|_| BackupExchangeError::Unauthorized)?;
    let transfer = if trust.unsigned.granted {
        active_transfer(app)?
    } else {
        CancellationToken::new()
    };
    let buddies = app.store().backup_buddies();
    match app.record_backup_trust_at(local, trust, now_ms) {
        Ok(hub_store::BackupTrustRecordOutcome::Stale { held_sequence }) => {
            #[cfg(feature = "swarm-hooks")]
            super::note_backup_trust_refusal();
            return Ok(Admitted::Stale {
                requester,
                held_sequence,
            });
        }
        Ok(_) => {}
        // A full disk keeps the standing already stored; the statement comes again with the
        // next meeting, and an offer is answered FULL by the hold below.
        Err(error) if error.is_disk_full() => {
            tracing::info!(peer = ?requester, "backup buddies: the disk is full; trust kept as stored");
        }
        Err(_) => return Err(BackupExchangeError::Invalid),
    }
    let standing = buddies
        .trust(local, requester)
        .map_err(|_| BackupExchangeError::State)?;
    if request.file_len != 0
        && (!trust.unsigned.granted || !standing.mutual() || standing.peer.as_ref() != Some(trust))
    {
        return Err(BackupExchangeError::Unauthorized);
    }
    Ok(Admitted::Friend {
        requester,
        transfer,
        standing: Box::new(standing),
    })
}

fn answer(
    app: &Arc<HubApp>,
    device: &hub_crypto::DeviceKeyBundle,
    local: AccountId,
    admitted: Admitted,
    request: BackupBuddyRequest,
    file: Option<Vec<u8>>,
    now_ms: u64,
) -> Result<Answer, BackupExchangeError> {
    let buddies = app.store().backup_buddies();
    let (requester, standing, transfer) = match admitted {
        Admitted::Retrieve { owner } => return serve_retrieve(app, local, owner, &request),
        Admitted::Relink { owner } => return Ok(serve_relink(app, device, local, owner)),
        Admitted::Spaces { owner } => return Ok(serve_spaces(app, local, owner)),
        Admitted::Stale {
            requester,
            held_sequence,
        } => {
            let standing = buddies
                .trust(local, requester)
                .map_err(|_| BackupExchangeError::State)?;
            let refused = response_with_held_sequence(
                BackupBuddyOutcome::NOT_TRUSTED,
                standing
                    .own
                    .filter(|own| !own.unsigned.granted || app.friend_backup_exchange_enabled()),
                None,
                0,
                held_sequence,
            );
            return Ok((refused, Vec::new()));
        }
        Admitted::Friend {
            requester,
            standing,
            transfer,
        } => (requester, *standing, transfer),
    };
    if !standing.mutual()
        || !request.trust.as_ref().is_some_and(|s| s.unsigned.granted)
        || transfer.is_cancelled()
        || !app.friend_backup_exchange_enabled()
    {
        let own = standing
            .own
            .filter(|own| !own.unsigned.granted || app.friend_backup_exchange_enabled());
        let refused = response(BackupBuddyOutcome::NOT_TRUSTED, own, None, 0);
        return Ok((refused, Vec::new()));
    }
    if let Some(file) = file {
        let kept = buddies
            .prepare_hold(local, requester, &file, now_ms, Some(&standing))
            .and_then(|commit| {
                // A cancelled spawn_blocking task can finish after Off and even
                // after a subsequent On. Check the original transfer too.
                if !app.is_backup_friend(local, requester).unwrap_or(false) {
                    return Err(hub_store::BackupBuddyStoreError::NotTrusted);
                }
                app.with_friend_backup_exchange(|| {
                    if transfer.is_cancelled() {
                        Err(hub_store::BackupBuddyStoreError::NotTrusted)
                    } else {
                        commit()
                    }
                })
                .ok_or(hub_store::BackupBuddyStoreError::NotTrusted)?
            });
        match kept {
            Ok(outcome) => {
                tracing::info!(peer = ?requester, ?outcome, bytes = file.len(), "backup buddies: kept a friend's backup copy");
                app.notify_backup_buddies_changed(local);
            }
            Err(error) => {
                tracing::info!(peer = ?requester, %error, "backup buddies: refused a friend's backup copy");
                let outcome = if error.is_disk_full() {
                    BackupBuddyOutcome::FULL
                } else {
                    BackupBuddyOutcome::REFUSED
                };
                let refused = response(outcome, standing.own, None, 0);
                return Ok((refused, Vec::new()));
            }
        }
    }
    let held = buddies
        .held_files(requester)
        .map_err(|_| BackupExchangeError::State)?;
    if held.chained.is_some() || held.other.is_some() {
        app.with_friend_backup_exchange(|| {
            if transfer.is_cancelled() {
                return Err(BackupExchangeError::Unauthorized);
            }
            buddies
                .mark_challenged(local, requester, &standing, &held, now_ms)
                .map_err(|_| BackupExchangeError::State)
        })
        .ok_or(BackupExchangeError::Unauthorized)??;
    }
    let (mut answer, _) = held_answer(held, requester, local, &request.nonce);
    // A MEET answers OK with what it holds, if anything; only RETRIEVE sends the files.
    answer.outcome = BackupBuddyOutcome::OK;
    answer.trust = standing.own;
    Ok((answer, Vec::new()))
}

/// Hands both copies held of `owner`'s backup to the claimant a verified RETRIEVE names (A5).
fn serve_retrieve(
    app: &HubApp,
    local: AccountId,
    owner: AccountId,
    request: &BackupBuddyRequest,
) -> Result<Answer, BackupExchangeError> {
    // Admission already verified the owner's root signature, bound to
    // both endpoints, its expiry and replay nonce. For a sibling the
    // owner's row is our own sealed backup, kept under (local, local).
    if owner != local && !app.friend_backup_exchange_enabled() {
        return Err(BackupExchangeError::Unauthorized);
    }
    let held = app
        .store()
        .backup_buddies()
        .held_files(owner)
        .map_err(|_| BackupExchangeError::State)?;
    tracing::info!(
        ?owner,
        held = held.chained.is_some(),
        other = held.other.is_some(),
        sibling = owner == local,
        "backup buddies: a restored device asked for its backup"
    );
    let (mut answer, files) = held_answer(held, owner, local, &request.nonce);
    if owner != local && !files.is_empty() {
        current_offer_trust(app, local, owner)?;
    }
    answer.file_len = files.first().map_or(0, |file| file.len() as u32);
    answer.other_file_len = files.get(1).map_or(0, |file| file.len() as u32);
    Ok((answer, files))
}

/// The OK answer naming both copies held of `owner`'s backup with their proofs, and their
/// files in that order; NOT_HELD when there is none. The file lengths stay zero: only a
/// RETRIEVE sends the files.
fn held_answer(
    held: hub_store::HeldBackupFiles,
    owner: AccountId,
    holder: AccountId,
    nonce: &[u8; 32],
) -> Answer {
    // The wire requires a first descriptor even if only Other verified.
    let mut copies = [held.chained, held.other].into_iter().flatten();
    let Some((first, file)) = copies.next() else {
        return (
            response(BackupBuddyOutcome::NOT_HELD, None, None, 0),
            Vec::new(),
        );
    };
    let mut answer = response(
        BackupBuddyOutcome::OK,
        None,
        Some(held_copy(&first, owner, holder, nonce, &file)),
        0,
    );
    let mut files = vec![file];
    if let Some((other, file)) = copies.next() {
        answer.other = Some(held_copy(&other, owner, holder, nonce, &file));
        files.push(file);
    }
    (answer, files)
}

fn held_copy(
    held: &HeldBackupMeta,
    owner: AccountId,
    holder: AccountId,
    nonce: &[u8; 32],
    file: &[u8],
) -> BackupHeldCopy {
    BackupHeldCopy {
        backup_version: held.backup_version,
        ciphertext_hash: held.ciphertext_hash,
        proof: backup_possession_proof(owner, holder, nonce, file),
    }
}

fn response(
    outcome: BackupBuddyOutcome,
    trust: Option<SignedBackupTrust>,
    held: Option<BackupHeldCopy>,
    file_len: usize,
) -> BackupBuddyResponse {
    BackupBuddyResponse {
        version: WireVersion::new(),
        outcome,
        trust,
        held,
        file_len: file_len as u32,
        other: None,
        other_file_len: 0,
        ext: Default::default(),
    }
}

/// [`response`] telling the owner which trust sequence this holder already has.
fn response_with_held_sequence(
    outcome: BackupBuddyOutcome,
    trust: Option<SignedBackupTrust>,
    held: Option<BackupHeldCopy>,
    file_len: usize,
    held_sequence: u64,
) -> BackupBuddyResponse {
    let mut response = response(outcome, trust, held, file_len);
    response.ext.held_sequence = Some(held_sequence);
    response
}

/// Meets `peer`: exchanges trust statements, challenges the copy it holds of this account's
/// newest backup, and hands over that backup when the copy is missing, stale or wrong.
pub(super) async fn meet(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    peer: AccountId,
    now_ms: u64,
) -> Result<MeetOutcome, BackupExchangeError> {
    let identity = app
        .store()
        .local_identity()
        .map_err(|_| BackupExchangeError::State)?
        .ok_or(BackupExchangeError::State)?;
    let local = identity.account_id();
    let local_endpoint = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
    let own = app
        .store()
        .backup_buddies()
        .trust(local, peer)
        .map_err(|_| BackupExchangeError::State)?
        .own
        .ok_or(BackupExchangeError::Unauthorized)?;
    let transfer = if own.unsigned.granted {
        active_transfer(app)?
    } else {
        CancellationToken::new()
    };
    let own_copy = if own.unsigned.granted {
        let reader = Arc::clone(app);
        tokio::task::spawn_blocking(move || reader.store().backup_buddies().held_file(local))
            .await
            .map_err(|_| BackupExchangeError::State)?
            .map_err(|_| BackupExchangeError::State)?
    } else {
        None
    };
    let providers = crate::profile_photo::participants(app, local, local_endpoint, peer, None)
        .map_err(|_| BackupExchangeError::Unauthorized)?;
    // Every device dialed refused the protocol with a confirmed refusal: the shortest block
    // left; `None` once one failed otherwise.
    let mut blocked: Option<Option<std::time::Duration>> = None;
    for provider in providers {
        let Ok(address) = crate::profile_photo::provider_address(app, local, peer, provider) else {
            continue;
        };
        let attempt = tokio::select! {
            biased;
            () = transfer.cancelled() => return Err(BackupExchangeError::Unauthorized),
            result = meet_device(app, endpoint, address, &own, own_copy.as_ref(), now_ms, &transfer) => result,
        };
        if let Err(error) = &attempt {
            let so_far = blocked.unwrap_or(Some(std::time::Duration::MAX));
            blocked = Some(so_far.zip(error.refusal_block()).map(|(a, b)| a.min(b)));
        }
        if let Ok(outcome) = attempt {
            return Ok(outcome);
        }
    }
    Err(match blocked.flatten() {
        Some(retry_after) => BackupExchangeError::PeerLacksProtocol { retry_after },
        None => BackupExchangeError::Unreachable,
    })
}

/// A grant may be cancelled during the challenge, verification or local I/O.
/// Commit only under the same policy and trust revisions that issued it.
fn record_proof(
    app: &HubApp,
    held: &HeldBackupMeta,
    peer: AccountId,
    standing: &BackupTrustStanding,
    verified_at_ms: u64,
    transfer: &CancellationToken,
) -> Result<MeetOutcome, BackupExchangeError> {
    let local = held.owner;
    if transfer.is_cancelled() || !app.friend_backup_exchange_enabled() {
        return Err(BackupExchangeError::Unauthorized);
    }
    let check = BackupHolderCheck {
        holder: peer,
        backup_version: held.backup_version,
        ciphertext_hash: held.ciphertext_hash,
        verified_at_ms,
    };
    let buddies = app.store().backup_buddies();
    let commit = crate::run_store_work(|| buddies.prepare_holder_check(local, standing, check))
        .map_err(|_| BackupExchangeError::State)?;
    if !app.is_backup_friend(local, peer).unwrap_or(false) {
        return Err(BackupExchangeError::Unauthorized);
    }
    app.with_friend_backup_exchange(|| {
        if transfer.is_cancelled() {
            return Err(BackupExchangeError::Unauthorized);
        }
        commit().map_err(|_| BackupExchangeError::State)
    })
    .ok_or(BackupExchangeError::Unauthorized)??;
    app.notify_backup_buddies_changed(local);
    Ok(MeetOutcome::Verified)
}

fn record_response_trust(
    app: &HubApp,
    local: AccountId,
    peer: AccountId,
    response: &BackupBuddyResponse,
) -> Result<(), BackupExchangeError> {
    if let Some(trust) = &response.trust {
        if trust.unsigned.grantor != peer || trust.unsigned.grantee != local {
            return Err(BackupExchangeError::Invalid);
        }
        app.record_backup_trust(local, trust)
            .map_err(|_| BackupExchangeError::Invalid)?;
    }
    Ok(())
}

async fn meet_device(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    address: IrohEndpointAddr,
    own: &SignedBackupTrust,
    own_copy: Option<&(HeldBackupMeta, Vec<u8>)>,
    verified_at_ms: u64,
    transfer: &CancellationToken,
) -> Result<MeetOutcome, BackupExchangeError> {
    let (local, peer) = (own.unsigned.grantor, own.unsigned.grantee);
    let before = app
        .store()
        .backup_buddies()
        .trust(local, peer)
        .map_err(|_| BackupExchangeError::State)?;
    if before.own.as_ref() != Some(own)
        || transfer.is_cancelled()
        || (own.unsigned.granted && !app.friend_backup_exchange_enabled())
    {
        return Err(BackupExchangeError::Unauthorized);
    }
    let mut nonce = fresh_nonce()?;
    let (mut response, _) = exchange(
        endpoint,
        address.clone(),
        &request(
            BackupBuddyRequestKind::MEET,
            Some(own.clone()),
            nonce,
            0,
            None,
        ),
        None,
    )
    .await?;
    // A holder whose stored statement is ahead of ours names that sequence. Only a revocation
    // is renewed automatically, and only once per peer per ten minutes; a stale grant yields to
    // the holder's standing statement instead of reviving an older grant.
    let now = now_ms();
    let held_limit = now.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
    if response.outcome == BackupBuddyOutcome::NOT_TRUSTED
        && !own.unsigned.granted
        && let Some(held_sequence) = response.ext.held_sequence
        && held_sequence > own.unsigned.sequence
        && held_sequence <= held_limit
    {
        let held_sequence = held_sequence.min(held_limit);
        app.note_backup_trust_floor(local, peer, held_sequence);
        if app.admit_backup_trust_renewal(local, peer, now)
            && let Some(renewed) = refreshed_trust(app, local, peer, own, held_sequence).await
        {
            let retry_nonce = fresh_nonce()?;
            response = exchange(
                endpoint,
                address.clone(),
                &request(
                    BackupBuddyRequestKind::MEET,
                    Some(renewed),
                    retry_nonce,
                    0,
                    None,
                ),
                None,
            )
            .await?
            .0;
            nonce = retry_nonce;
        }
    }
    record_response_trust(app, local, peer, &response)?;
    let Some((held, file)) = own_copy.filter(|_| response.outcome == BackupBuddyOutcome::OK) else {
        return Ok(MeetOutcome::Exchanged);
    };
    if before.mutual() && proves(&response, held, local, peer, &nonce, file) {
        return record_proof(app, held, peer, &before, verified_at_ms, transfer);
    }
    // A new reciprocal grant can authorize a fresh OFFER, never a proof
    // retroactively attributed to the earlier MEET.
    let standing = current_offer_trust(app, local, peer)?;
    if standing.own.as_ref() != Some(own) || transfer.is_cancelled() {
        return Err(BackupExchangeError::Unauthorized);
    }
    let nonce = fresh_nonce()?;
    let offer = request(
        BackupBuddyRequestKind::OFFER,
        standing.own.clone(),
        nonce,
        file.len(),
        None,
    );
    // Test-only: the bot swarm's corrupted newest backup (`swarm_hooks`).
    #[cfg(feature = "swarm-hooks")]
    let offered = crate::swarm_hooks::backup_offer(file);
    #[cfg(not(feature = "swarm-hooks"))]
    let offered = std::borrow::Cow::Borrowed(file.as_slice());
    let (response, _) = exchange(
        endpoint,
        address,
        &offer,
        Some(BackupOffer {
            bytes: offered.as_ref(),
            app,
            local,
            peer,
            standing: &standing,
            transfer,
        }),
    )
    .await?;
    record_response_trust(app, local, peer, &response)?;
    if response.outcome == BackupBuddyOutcome::OK
        && proves(&response, held, local, peer, &nonce, file)
    {
        record_proof(app, held, peer, &standing, verified_at_ms, transfer)
    } else if response.outcome == BackupBuddyOutcome::FULL {
        tracing::info!(
            ?peer,
            "backup buddies: the buddy's disk is full; offered again later"
        );
        Ok(MeetOutcome::HolderFull)
    } else {
        Ok(MeetOutcome::Refused)
    }
}

/// The holder answered this exact challenge over this exact version of the file, in either of
/// its two copies (A5).
fn proves(
    response: &BackupBuddyResponse,
    held: &HeldBackupMeta,
    owner: AccountId,
    holder: AccountId,
    nonce: &[u8; 32],
    file: &[u8],
) -> bool {
    let proof = backup_possession_proof(owner, holder, nonce, file);
    [response.held, response.other]
        .into_iter()
        .flatten()
        .any(|answer| {
            answer.backup_version == held.backup_version
                && answer.ciphertext_hash == held.ciphertext_hash
                && answer.proof == proof
        })
}

/// Asks the holder at `candidate` for the copy it holds of the root's account, with a request
/// the root signs for this `claimant` endpoint: the verified copy, or `None` when it holds none.
/// A RETRIEVE or RELINK of the root's account, which the root signs for the holder at
/// `candidate` and this `claimant` endpoint under a fresh nonce.
fn root_signed_request(
    kind: BackupBuddyRequestKind,
    candidate: &IrohEndpointAddr,
    root: &RootSigningKey,
    claimant: IrohEndpointId,
) -> Result<BackupBuddyRequest, BackupExchangeError> {
    let nonce = fresh_nonce()?;
    let signed = root
        .sign_backup_retrieve(BackupRetrieveUnsigned {
            version: WireVersion::new(),
            owner: root.account_id(),
            holder_endpoint_id: IrohEndpointId::from_bytes(*candidate.id.as_bytes()),
            claimant_endpoint_id: claimant,
            nonce,
            ext: hub_core::account_backup_buddy::BackupRetrieveExt {
                expires_at_ms: Some(
                    hub_core::time::unix_now_ms_saturating()
                        + hub_core::account_backup_buddy::BACKUP_RETRIEVE_WINDOW_MS,
                ),
                ..Default::default()
            },
        })
        .map_err(|_| BackupExchangeError::Invalid)?;
    Ok(request(kind, None, nonce, 0, Some(signed)))
}

/// RETRIEVE: both verified copies the holder keeps of the root's account (A5), the chained one
/// first; empty when it holds none.
pub(crate) async fn fetch_held_copies(
    endpoint: &IrohEndpoint,
    candidate: IrohEndpointAddr,
    root: &RootSigningKey,
    claimant: IrohEndpointId,
) -> Result<Vec<(RestoreCopyKey, Vec<u8>)>, BackupExchangeError> {
    let owner = root.account_id();
    let retrieve =
        root_signed_request(BackupBuddyRequestKind::RETRIEVE, &candidate, root, claimant)?;
    let (response, files) = exchange(endpoint, candidate, &retrieve, None).await?;
    verified_copies(owner, response, files)
}

fn verified_copies(
    owner: AccountId,
    response: BackupBuddyResponse,
    files: Vec<Vec<u8>>,
) -> Result<Vec<(RestoreCopyKey, Vec<u8>)>, BackupExchangeError> {
    if response.outcome != BackupBuddyOutcome::OK {
        return if files.is_empty()
            && response.held.is_none()
            && response.other.is_none()
            && response.file_len == 0
            && response.other_file_len == 0
        {
            Ok(Vec::new())
        } else {
            Err(BackupExchangeError::Invalid)
        };
    }
    // An OK RETRIEVE must carry exactly one complete file per descriptor.
    // Check the entire frame before trusting even the first copy.
    if response.held.is_none()
        || response.file_len == 0
        || response.other.is_some() != (response.other_file_len != 0)
        || files.len() != 1 + usize::from(response.other.is_some())
        || files[0].len() != response.file_len as usize
        || files
            .get(1)
            .is_some_and(|file| file.len() != response.other_file_len as usize)
    {
        return Err(BackupExchangeError::Invalid);
    }
    let named = [response.held, response.other].into_iter().flatten();
    let mut copies = Vec::with_capacity(files.len());
    for (held, file) in named.zip(files) {
        let Ok(key) = RestoreCopyKey::verify(owner, &file) else {
            continue;
        };
        if key.version == held.backup_version && key.ciphertext_hash == held.ciphertext_hash {
            copies.push((key, file));
        }
    }
    if copies.is_empty() {
        return Err(BackupExchangeError::Invalid);
    }
    Ok(copies)
}

/// RELINK: asks the friend `holder` at `candidate`, which proved it still holds this account's
/// restore grant, for its friend invite, with a request the root signs for this `claimant`
/// endpoint. `None` when the friend no longer holds this account as a friend. The invite must
/// name `holder`: a friend's device never answers for another account.
pub(crate) async fn fetch_relink_invite(
    endpoint: &IrohEndpoint,
    candidate: IrohEndpointAddr,
    root: &RootSigningKey,
    claimant: IrohEndpointId,
    holder: AccountId,
) -> Result<Option<FriendInvite>, BackupExchangeError> {
    let relink = root_signed_request(BackupBuddyRequestKind::RELINK, &candidate, root, claimant)?;
    let (response, files) = exchange(endpoint, candidate, &relink, None).await?;
    let Some(bytes) = files
        .into_iter()
        .next()
        .filter(|_| response.outcome == BackupBuddyOutcome::INVITE)
    else {
        return Ok(None);
    };
    let discovery = decode_canonical_body::<FriendDiscovery>(&bytes)
        .map_err(|_| BackupExchangeError::Invalid)?;
    if discovery.account_id != holder {
        return Err(BackupExchangeError::Invalid);
    }
    FriendInvite::new(&discovery)
        .map(Some)
        .map_err(|_| BackupExchangeError::Invalid)
}

/// Answers a RELINK of `owner`: this account's friend invite while `owner` is its accepted,
/// unblocked friend, else NOT_HELD. Holding the owner's restore grant is not enough here; the
/// friendship itself must still stand on this side.
fn serve_relink(
    app: &HubApp,
    device: &hub_crypto::DeviceKeyBundle,
    local: AccountId,
    owner: AccountId,
) -> Answer {
    let not_held = || {
        (
            response(BackupBuddyOutcome::NOT_HELD, None, None, 0),
            Vec::new(),
        )
    };
    if owner == local || !app.is_backup_friend(local, owner).unwrap_or(false) {
        return not_held();
    }
    let name = app.short_codes().local_label(local).unwrap_or_default();
    let invite = match app.current_friend_invite(device, &name) {
        Ok(invite) => invite,
        Err(error) => {
            tracing::info!(%error, "backup buddies: no friend invite for a restored friend");
            return not_held();
        }
    };
    let bytes = invite.discovery_bytes().to_vec();
    if bytes.is_empty() || bytes.len() > MAX_RELINK_INVITE_BYTES {
        return not_held();
    }
    tracing::info!(
        ?owner,
        "backup buddies: a restored friend asked to re-link; sent this account's invite"
    );
    (
        response(BackupBuddyOutcome::INVITE, None, None, bytes.len()),
        vec![bytes],
    )
}

/// Rank 35, SPACES: asks the friend `holder` at `candidate` for the Spaces it shares with
/// this account, with a request the root signs for this `claimant` endpoint, as RELINK does.
/// `None` when the friend no longer holds this account as a friend.
pub(crate) async fn fetch_shared_spaces(
    endpoint: &IrohEndpoint,
    candidate: IrohEndpointAddr,
    root: &RootSigningKey,
    claimant: IrohEndpointId,
) -> Result<Option<SpaceRecoveryDirectory>, BackupExchangeError> {
    let ask = root_signed_request(BackupBuddyRequestKind::SPACES, &candidate, root, claimant)?;
    let (response, files) = exchange(endpoint, candidate, &ask, None).await?;
    let Some(bytes) = files
        .into_iter()
        .next()
        .filter(|_| response.outcome == BackupBuddyOutcome::SPACES)
    else {
        return Ok(None);
    };
    decode_canonical_body::<SpaceRecoveryDirectory>(&bytes)
        .map(Some)
        .map_err(|_| BackupExchangeError::Invalid)
}

/// Answers a SPACES ask of `owner`: the Spaces this account and `owner` are both members of,
/// while `owner` is this account's accepted, unblocked friend, else NOT_HELD. A Space `owner`
/// is not a member of is never named (`crate::scoped_room`'s `spaces_shared_with`).
fn serve_spaces(app: &Arc<HubApp>, local: AccountId, owner: AccountId) -> Answer {
    let not_held = || {
        (
            response(BackupBuddyOutcome::NOT_HELD, None, None, 0),
            Vec::new(),
        )
    };
    if owner == local || !app.is_backup_friend(local, owner).unwrap_or(false) {
        return not_held();
    }
    let Some(bytes) = crate::account_restore::spaces::shared_directory(app, owner)
        .and_then(|directory| encode_canonical_body(&directory).ok())
    else {
        return not_held();
    };
    tracing::info!(
        ?owner,
        bytes = bytes.len(),
        "backup buddies: a restored friend asked for the Spaces we share"
    );
    (
        response(BackupBuddyOutcome::SPACES, None, None, bytes.len()),
        vec![bytes],
    )
}

/// What one ask of a friend's device for this account's copies found, outside a restore.
pub(crate) enum FetchedBackup {
    /// The verified copies the friend holds (A5): the chained one first, at most two.
    Copies(Vec<Vec<u8>>),
    /// The friend holds no copy.
    NotHeld,
    /// The device did not answer, or its answer did not verify.
    Failed,
}

/// Asks the holder at `candidate` for the copy it holds of the root's account, as
/// [`retrieve_backup_for_restore`] does, but keeps nothing: the caller decides what to do with it.
pub(crate) async fn fetch_backup_copy(
    endpoint: &IrohEndpoint,
    candidate: IrohEndpointAddr,
    root: &RootSigningKey,
    claimant: IrohEndpointId,
) -> FetchedBackup {
    match fetch_held_copies(endpoint, candidate, root, claimant).await {
        Ok(copies) if copies.is_empty() => FetchedBackup::NotHeld,
        Ok(copies) => FetchedBackup::Copies(copies.into_iter().map(|(_, file)| file).collect()),
        Err(error) => {
            tracing::info!(%error, "backup: asking a friend's device for the backup failed");
            FetchedBackup::Failed
        }
    }
}

/// Asks the holder at `candidate` -- found while restoring from the recovery words -- for both
/// copies it holds of `owner`'s backup, with a request the recovered root signs for this
/// `claimant` endpoint. A5: each verified copy goes to the adoption journal unless a copy at
/// least as new is already there, and every one is kept for the merge after the install
/// by the restore worker, so the copy the journal passes over is merged too.
pub(crate) async fn retrieve_backup_for_restore(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    candidate: IrohEndpointAddr,
    root: &RootSigningKey,
    claimant: IrohEndpointId,
) -> RetrieveOutcome {
    let attempt = async {
        let copies = fetch_held_copies(endpoint, candidate, root, claimant).await?;
        if copies.is_empty() {
            tracing::info!("restore: the device holds no copy of this account's backup");
            return Ok::<_, BackupExchangeError>(RetrieveOutcome::NotHeld);
        }
        // #64: a copy this very device sealed after its restore is no recovery.
        let own_device = app
            .store()
            .local_identity()
            .ok()
            .flatten()
            .map(|identity| identity.device_id());
        let mut keys = Vec::with_capacity(copies.len());
        let mut journaled = false;
        let mut refused = false;
        for (held, file) in copies {
            if own_device == Some(held.version.author_device_id) {
                tracing::info!(
                    version = held.version.counter,
                    "restore: the holder has this device's own post-restore copy; not offered"
                );
                continue;
            }
            // A successful receive is replayable, even if the journal already holds
            // a different copy. A failed save follows the ordinary fetch retry path.
            let Some(offer) = app
                .receive_restore_offer(&file)
                .map_err(|_| BackupExchangeError::State)?
            else {
                refused = true;
                continue;
            };
            let kept = offer.journaled();
            tracing::info!(
                version = held.version.counter,
                bytes = file.len(),
                kept,
                "restore: the device answered with a verified backup copy"
            );
            keys.push(held);
            journaled |= kept;
        }
        Ok(if keys.is_empty() && refused {
            RetrieveOutcome::NotHeld
        } else if keys.is_empty() {
            RetrieveOutcome::OwnCopy
        } else {
            RetrieveOutcome::Copies { keys, journaled }
        })
    };
    match attempt.await {
        Ok(outcome) => outcome,
        Err(error) => {
            tracing::info!(%error, "restore: asking a device for the backup failed");
            RetrieveOutcome::Failed
        }
    }
}

/// What one ask for this account's backup at a friend's device found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RetrieveOutcome {
    /// Exact verified answers from this connection, even when a prior
    /// review kept them out of the adoption journal.
    Copies {
        keys: Vec<RestoreCopyKey>,
        journaled: bool,
    },
    /// The friend holds no copy.
    NotHeld,
    /// The friend holds only copies this device sealed after its restore (#64).
    OwnCopy,
    /// The device did not answer, or its answer did not verify.
    Failed,
}

fn request(
    kind: BackupBuddyRequestKind,
    trust: Option<SignedBackupTrust>,
    nonce: [u8; 32],
    file_len: usize,
    retrieve: Option<hub_core::account_backup_buddy::SignedBackupRetrieve>,
) -> BackupBuddyRequest {
    BackupBuddyRequest {
        version: WireVersion::new(),
        kind,
        trust,
        nonce,
        file_len: file_len as u32,
        retrieve,
        ext: OpaqueExtensions::default(),
    }
}

struct BackupOffer<'a> {
    bytes: &'a [u8],
    app: &'a HubApp,
    local: AccountId,
    peer: AccountId,
    standing: &'a BackupTrustStanding,
    transfer: &'a CancellationToken,
}

fn active_transfer(app: &HubApp) -> Result<CancellationToken, BackupExchangeError> {
    let policy = app
        .friend_backup_policy
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !policy.enabled {
        return Err(BackupExchangeError::Unauthorized);
    }
    Ok(policy.transfer.clone())
}

fn current_offer_trust(
    app: &HubApp,
    local: AccountId,
    peer: AccountId,
) -> Result<BackupTrustStanding, BackupExchangeError> {
    let standing = app
        .with_friend_backup_exchange(|| app.store().backup_buddies().trust(local, peer))
        .ok_or(BackupExchangeError::Unauthorized)?
        .map_err(|_| BackupExchangeError::State)?;
    if !standing.mutual() {
        return Err(BackupExchangeError::Unauthorized);
    }
    Ok(standing)
}

/// The root a stale trust reply may re-sign under: only the session vault cache an earlier
/// person-initiated unlock already holds. A peer-triggered path never opens the vault, so it
/// can never raise a platform unlock prompt.
async fn retry_root(app: &HubApp, account: AccountId) -> Option<RootVaultSession> {
    app.app_password_open_root(account).ok().flatten()
}

/// Re-signs a revocation above `held_sequence` after the holder reported it as stale, so the
/// owner can retry once. A revocation keeps its equal-sequence precedence. A grant is never
/// renewed automatically: a stale grant yields to the holder's standing statement.
async fn refreshed_trust(
    app: &HubApp,
    local: AccountId,
    peer: AccountId,
    own: &SignedBackupTrust,
    held_sequence: u64,
) -> Option<SignedBackupTrust> {
    if own.unsigned.granted {
        return None;
    }
    let now = now_ms();
    let limit = now.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
    let held_sequence = held_sequence.min(limit);
    let root = retry_root(app, local).await?;
    let sequence = held_sequence
        .saturating_add(1)
        .max(now)
        .max(own.unsigned.sequence.saturating_add(1))
        .min(limit);
    let statement = root
        .root()
        .sign_backup_trust(BackupTrustUnsigned {
            version: WireVersion::new(),
            grantor: local,
            grantee: peer,
            sequence,
            granted: false,
            ext: own.unsigned.ext.clone(),
        })
        .ok()?;
    root.lock();
    app.record_backup_trust_at(local, &statement, now).ok()?;
    Some(statement)
}

async fn exchange(
    endpoint: &IrohEndpoint,
    address: IrohEndpointAddr,
    request: &BackupBuddyRequest,
    file: Option<BackupOffer<'_>>,
) -> Result<Answer, BackupExchangeError> {
    let connection = HubDialer::new(HubProtocol::AccountBackup)
        .connect(endpoint, address)
        .await?;
    let mut stream = connection.open_bi().await?;
    let authorize = || {
        if let Some(offer) = &file {
            crate::profile_photo::authorize(
                offer.app,
                offer.local,
                IrohEndpointId::from_bytes(*endpoint.id().as_bytes()),
                offer.peer,
                IrohEndpointId::from_bytes(*connection.remote_id().as_bytes()),
            )
            .map_err(|_| BackupExchangeError::Unauthorized)?;
            if current_offer_trust(offer.app, offer.local, offer.peer)? != *offer.standing
                || offer.transfer.is_cancelled()
            {
                return Err(BackupExchangeError::Unauthorized);
            }
        }
        Ok(())
    };
    // Dialing and writing can yield: recheck immediately before transmission
    // and each bounded file chunk, so a revoked in-flight meeting stops too.
    authorize()?;
    write_wire_body(stream.send_mut(), request, CONTROL_TIMEOUT).await?;
    if let Some(offer) = &file {
        write_file_checked(&mut stream, offer.bytes, authorize).await?;
    }
    stream.finish_request()?;
    let response: BackupBuddyResponse = read_wire_body(stream.recv_mut(), CHUNK_TIMEOUT).await?;
    let mut files = Vec::new();
    for length in [response.file_len, response.other_file_len] {
        if length != 0 {
            files.push(read_file(&mut stream, length).await?);
        }
    }
    stream.require_response_end(CONTROL_TIMEOUT).await?;
    Ok((response, files))
}

async fn write_file_checked(
    stream: &mut HubBiStream,
    file: &[u8],
    authorize: impl Fn() -> Result<(), BackupExchangeError>,
) -> Result<(), BackupExchangeError> {
    for piece in file.chunks(BACKUP_FILE_CHUNK_BYTES) {
        authorize()?;
        let chunk = BackupFileChunk {
            version: WireVersion::new(),
            bytes: BoundedBytes::new(piece.to_vec()).map_err(|_| BackupExchangeError::Invalid)?,
            ext: OpaqueExtensions::default(),
        };
        write_wire_body(stream.send_mut(), &chunk, CHUNK_TIMEOUT).await?;
    }
    Ok(())
}

/// Reads exactly the chunks a `length`-byte file takes; every chunk but the last is full.
async fn read_file(stream: &mut HubBiStream, length: u32) -> Result<Vec<u8>, BackupExchangeError> {
    if length as usize > MAX_ACCOUNT_BACKUP_BYTES {
        return Err(BackupExchangeError::Invalid);
    }
    let chunks = backup_file_chunks(length);
    // The buffer grows with each chunk received, never by the peer's declared length alone.
    let mut file = Vec::new();
    for index in 0..chunks {
        let chunk: BackupFileChunk = read_wire_body(stream.recv_mut(), CHUNK_TIMEOUT).await?;
        let expected = if index + 1 == chunks {
            length as usize - index * BACKUP_FILE_CHUNK_BYTES
        } else {
            BACKUP_FILE_CHUNK_BYTES
        };
        append_chunk(&mut file, chunk.bytes.as_slice(), expected)?;
    }
    Ok(file)
}

/// Appends one received chunk of `expected` bytes; the buffer reserves only what arrived.
fn append_chunk(
    file: &mut Vec<u8>,
    chunk: &[u8],
    expected: usize,
) -> Result<(), BackupExchangeError> {
    if chunk.len() != expected {
        return Err(BackupExchangeError::Invalid);
    }
    // Geometric growth keeps a full transfer linear without reserving the
    // declared file size for a peer that sends a single chunk.
    file.extend_from_slice(chunk);
    Ok(())
}

fn fresh_nonce() -> Result<[u8; 32], BackupExchangeError> {
    let mut nonce = [0; 32];
    OsEntropy.fill(&mut nonce)?;
    Ok(nonce)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

#[cfg(test)]
mod read_file_tests {
    use super::*;

    /// Rank 35: an older friend that cannot read a SPACES ask, or answers it in a way this
    /// build cannot read, is done with, not asked again; a device that did not answer is.
    #[test]
    fn only_an_unreachable_friend_is_asked_for_spaces_again() {
        assert!(BackupExchangeError::Invalid.is_from_older_build());
        assert!(
            BackupExchangeError::Frame(hub_net::FrameIoError::Canonical(
                hub_core::codec::CanonicalWireError::NonCanonical
            ))
            .is_from_older_build()
        );
        assert!(!BackupExchangeError::Unreachable.is_from_older_build());
        assert!(
            !BackupExchangeError::Frame(hub_net::FrameIoError::ReadTimeout).is_from_older_build()
        );
    }

    /// A peer that declares the largest file and sends one chunk costs one chunk of memory.
    #[test]
    fn the_file_buffer_grows_per_received_chunk() {
        let mut file = Vec::new();
        let chunk = vec![7_u8; 1_000];
        append_chunk(&mut file, &chunk, 1_000).unwrap();
        assert_eq!(file.len(), 1_000);
        assert!(file.capacity() < BACKUP_FILE_CHUNK_BYTES);
        assert!(matches!(
            append_chunk(&mut file, &chunk, 999),
            Err(BackupExchangeError::Invalid)
        ));
        assert_eq!(file.len(), 1_000);
    }
}

#[cfg(test)]
mod trust_tests {
    use super::*;
    use crate::account_backup_buddies::tests::{account, root};
    use hub_core::account_backup::AccountBackupVersion;
    use hub_core::account_backup_buddy::BackupTrustUnsigned;

    fn copy(signer: &RootVaultSession, counter: u64) -> (HeldBackupMeta, Vec<u8>) {
        let owner = signer.root().account_id();
        let backup_version = AccountBackupVersion {
            counter,
            author_device_id: hub_core::ids::DeviceId::from_bytes([9; 32]),
        };
        let file = signer
            .seal_account_backup(backup_version, 1, b"copy", &mut OsEntropy)
            .unwrap();
        let verified = verify_account_backup(&file, owner).unwrap();
        (
            HeldBackupMeta {
                owner,
                backup_version,
                ciphertext_hash: verified.envelope().unsigned.ciphertext_hash,
                file_len: file.len() as u32,
                received_at_ms: 1,
                challenged_at_ms: 0,
            },
            file,
        )
    }

    #[test]
    fn hold_003_the_only_good_copy_answers_the_challenge_and_retrieval() {
        let (app, _dir) = account();
        let (meta, bytes) = copy(&root(&app), 1);
        let holder = AccountId::from_bytes([4; 32]);
        let nonce = [5; 32];
        let held = hub_store::HeldBackupFiles {
            chained: None,
            other: Some((meta, bytes.clone())),
        };
        let (reply, files) = held_answer(held, meta.owner, holder, &nonce);
        assert_eq!(reply.outcome, BackupBuddyOutcome::OK);
        assert!(reply.held.is_some() && reply.other.is_none());
        assert!(proves(&reply, &meta, meta.owner, holder, &nonce, &bytes));
        assert_eq!(files, vec![bytes]);
    }

    #[test]
    fn hold_003_framing_is_atomic_but_each_signed_file_is_independent() {
        let (app, _dir) = account();
        let signer = root(&app);
        let owner = signer.root().account_id();
        let held = hub_store::HeldBackupFiles {
            chained: Some(copy(&signer, 1)),
            other: Some(copy(&signer, 2)),
        };
        let (mut reply, files) = held_answer(held, owner, AccountId::from_bytes([3; 32]), &[4; 32]);
        reply.file_len = files[0].len() as u32;
        reply.other_file_len = files[1].len() as u32;
        for bad in 0..2 {
            let mut damaged = files.clone();
            // The last envelope byte is in the signature. Preserve framing
            // and ciphertext to exercise independent signature verification.
            let signed = verify_account_backup(&damaged[bad], owner).unwrap();
            let signature_end = damaged[bad].len() - signed.ciphertext().len();
            damaged[bad][signature_end - 1] ^= 1;
            let good = verified_copies(owner, reply.clone(), damaged).unwrap();
            assert_eq!(good.len(), 1);
            assert_eq!(good[0].1, files[1 - bad]);
            let mut mislabeled = reply.clone();
            let descriptor = if bad == 0 {
                mislabeled.held.as_mut()
            } else {
                mislabeled.other.as_mut()
            };
            descriptor.unwrap().ciphertext_hash[31] ^= 1;
            let good = verified_copies(owner, mislabeled, files.clone()).unwrap();
            assert_eq!(good.len(), 1);
            assert_eq!(good[0].1, files[1 - bad]);
        }
        assert!(verified_copies(owner, reply.clone(), vec![files[0].clone()]).is_err());
        let mut incomplete = reply.clone();
        incomplete.other_file_len = 0;
        assert!(verified_copies(owner, incomplete, vec![files[0].clone()]).is_err());
        let mut truncated = files.clone();
        truncated[1].pop();
        assert!(verified_copies(owner, reply.clone(), truncated).is_err());
        assert!(verified_copies(AccountId::from_bytes([1; 32]), reply, files).is_err());
    }

    #[test]
    fn off_003_disables_an_already_admitted_offer_and_friend_retrieval() {
        let (app, _dir) = account();
        let (friend, _friend_dir) = account();
        let (ours, theirs) = (root(&app), root(&friend));
        let (local, peer) = (ours.root().account_id(), theirs.root().account_id());
        let buddies = app.store().backup_buddies();
        for (signer, grantee) in [(&ours, peer), (&theirs, local)] {
            let grant = signer
                .root()
                .sign_backup_trust(BackupTrustUnsigned {
                    version: WireVersion::new(),
                    grantor: signer.root().account_id(),
                    grantee,
                    sequence: 1,
                    granted: true,
                    ext: Default::default(),
                })
                .unwrap();
            buddies.record_trust(local, &grant).unwrap();
        }
        let standing = buddies.trust(local, peer).unwrap();
        let old = copy(&theirs, 1).1;
        buddies.hold(local, peer, &old, 1).unwrap();
        let incoming = copy(&theirs, 2).1;
        let device = hub_crypto::DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let offer = request(
            BackupBuddyRequestKind::OFFER,
            standing.peer.clone(),
            [7; 32],
            incoming.len(),
            None,
        );
        let admitted = Admitted::Friend {
            requester: peer,
            transfer: active_transfer(&app).unwrap(),
            standing: Box::new(standing),
        };
        app.set_friend_backup_policy(false, || Ok(())).unwrap();
        let result = answer(&app, &device, local, admitted, offer, Some(incoming), 2);
        assert!(!matches!(result, Ok((reply, _)) if reply.outcome == BackupBuddyOutcome::OK));
        let held = buddies.held_files(peer).unwrap();
        assert_eq!(held.chained.unwrap().1, old);
        assert!(held.other.is_none());
        let retrieve = request(BackupBuddyRequestKind::RETRIEVE, None, [3; 32], 0, None);
        if let Ok((reply, files)) = serve_retrieve(&app, local, peer, &retrieve) {
            assert!(files.is_empty() && reply.held.is_none() && reply.other.is_none());
        }
        assert!(current_offer_trust(&app, local, peer).is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn off_003_late_proof_stays_cancelled_but_signed_withdrawal_reaches_the_holder() {
        use crate::account_backup_buddies::tests::{BuddyServer, befriend, bounded};
        let (app, _dir) = account();
        let (friend, _friend_dir) = account();
        let source = bounded(BuddyServer::start(app.clone())).await;
        let target = bounded(BuddyServer::start(friend.clone())).await;
        befriend(&app, &source, &friend, &target).await;
        let (local, peer) = (source.account(), target.account());
        let signer = root(&app);
        app.set_backup_buddy(Some(&signer), peer, true).unwrap();
        friend
            .set_backup_buddy(Some(&root(&friend)), local, true)
            .unwrap();
        let buddies = app.store().backup_buddies();
        // Exchange statements before producing a file so no proof exists yet.
        assert_eq!(
            bounded(meet(&app, source.node.endpoint(), peer, now_ms()))
                .await
                .unwrap(),
            MeetOutcome::Exchanged
        );
        let standing = buddies.trust(local, peer).unwrap();
        assert!(standing.mutual());
        let transfer = active_transfer(&app).unwrap();
        let (held, file) = copy(&signer, 1);
        app.keep_own_backup_for_buddies(&file, now_ms()).unwrap();
        let holder = friend.store().backup_buddies();
        holder.hold(peer, local, &file, now_ms()).unwrap();
        let late = || record_proof(&app, &held, peer, &standing, now_ms(), &transfer);
        app.set_friend_backup_policy(false, || Ok(())).unwrap();
        assert!(late().is_err());
        app.set_friend_backup_policy(true, || Ok(())).unwrap();
        assert!(late().is_err());
        assert!(buddies.holder_checks().unwrap().is_empty());
        assert_eq!(
            bounded(meet(&app, source.node.endpoint(), peer, now_ms()))
                .await
                .unwrap(),
            MeetOutcome::Verified
        );
        app.set_friend_backup_policy(false, || Ok(())).unwrap();
        friend.set_friend_backup_policy(false, || Ok(())).unwrap();
        app.set_backup_buddy(Some(&signer), peer, false).unwrap();
        assert_eq!(
            bounded(meet(&app, source.node.endpoint(), peer, now_ms()))
                .await
                .unwrap(),
            MeetOutcome::Exchanged
        );
        assert!(buddies.holder_checks().unwrap().is_empty());
        assert!(holder.held_file(local).unwrap().is_none());
        assert!(!holder.trust(peer, local).unwrap().mutual());
        bounded(target.shutdown()).await;
        bounded(source.shutdown()).await;
    }

    #[derive(Debug)]
    struct AlwaysOk(Arc<std::sync::atomic::AtomicUsize>);
    impl HubProtocolHandler for AlwaysOk {
        async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
            let mut stream = connection
                .accept_bi()
                .await
                .map_err(ProtocolAcceptError::from_err)?;
            let request: BackupBuddyRequest = read_wire_body(stream.recv_mut(), CONTROL_TIMEOUT)
                .await
                .map_err(ProtocolAcceptError::from_err)?;
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if request.file_len != 0 {
                read_file(&mut stream, request.file_len)
                    .await
                    .map_err(ProtocolAcceptError::from_err)?;
            }
            stream
                .require_request_end(CONTROL_TIMEOUT)
                .await
                .map_err(ProtocolAcceptError::from_err)?;
            write_wire_body(
                stream.send_mut(),
                &response(BackupBuddyOutcome::OK, None, None, 0),
                CONTROL_TIMEOUT,
            )
            .await
            .map_err(ProtocolAcceptError::from_err)?;
            stream
                .finish_response(CONTROL_TIMEOUT)
                .await
                .map_err(ProtocolAcceptError::from_err)
        }
    }

    /// LOW (review 2026-11-24): a peer-triggered renewal uses only the session vault cache. It
    /// never opens the platform-protected root, so a holder's reply cannot raise an OS prompt.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_peer_reply_never_opens_the_platform_root() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let identity = app
            .create_account(crate::InitialVaultProtector::WindowsUser)
            .unwrap()
            .account()
            .identity();
        app.store().vault().reset_vault_open_counts_for_test();
        assert!(retry_root(&app, identity.account_id()).await.is_none());
        assert_eq!(
            app.store().vault().vault_open_counts_for_test(),
            (0, 0),
            "no vault payload was opened from the peer-triggered path"
        );
    }

    #[tokio::test]
    async fn peer_ok_cannot_authorize_an_offer_after_local_revocation() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let owner = hub_crypto::AccountMnemonic::generate(&mut OsEntropy)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let peer = hub_crypto::AccountMnemonic::generate(&mut OsEntropy)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let local = owner.account_id();
        let buddy = peer.account_id();
        let statement = |root: &RootSigningKey, grantee, sequence, granted| {
            root.sign_backup_trust(BackupTrustUnsigned {
                version: WireVersion::new(),
                grantor: root.account_id(),
                grantee,
                sequence,
                granted,
                ext: OpaqueExtensions::default(),
            })
            .unwrap()
        };
        let buddies = app.store().backup_buddies();
        buddies
            .record_trust(local, &statement(&owner, buddy, 1, true))
            .unwrap();
        buddies
            .record_trust(local, &statement(&peer, local, 1, true))
            .unwrap();
        assert!(current_offer_trust(&app, local, buddy).is_ok());
        buddies
            .record_trust(local, &statement(&owner, buddy, 2, false))
            .unwrap();
        // A remote OK (including a fresh remote grant) never overrides this.
        buddies
            .record_trust(local, &statement(&peer, local, 2, true))
            .unwrap();
        assert!(matches!(
            current_offer_trust(&app, local, buddy),
            Err(BackupExchangeError::Unauthorized)
        ));
        let source = hub_net::EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[75; 32]),
            hub_net::EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let remote = hub_net::EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[76; 32]),
            hub_net::EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let router = hub_net::HubRouterBuilder::new(remote.clone())
            .accept_handler(HubProtocol::AccountBackup, AlwaysOk(Arc::clone(&requests)))
            .unwrap()
            .spawn()
            .unwrap();
        let revoked = buddies.trust(local, buddy).unwrap().own.unwrap();
        let copy = (
            HeldBackupMeta {
                owner: local,
                backup_version: hub_core::account_backup::AccountBackupVersion {
                    counter: 2,
                    author_device_id: hub_core::ids::DeviceId::from_bytes([1; 32]),
                },
                ciphertext_hash: [2; 32],
                file_len: 32,
                received_at_ms: 1,
                challenged_at_ms: 0,
            },
            vec![3; 32],
        );
        let result = tokio::time::timeout(
            Duration::from_secs(20),
            meet_device(
                &app,
                &source,
                remote.addr(),
                &revoked,
                Some(&copy),
                now_ms(),
                &CancellationToken::new(),
            ),
        )
        .await
        .unwrap();
        assert!(matches!(result, Err(BackupExchangeError::Unauthorized)));
        assert_eq!(
            requests.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "revocation-only MEET must not be followed by OFFER"
        );
        router.shutdown().await.unwrap();
        remote.close().await;
        source.close().await;
    }
}
