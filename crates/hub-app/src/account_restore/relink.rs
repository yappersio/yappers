//! Re-linking with friends after a restore from the recovery words (REC-11, rank 35).
//!
//! A restored device that found no backup holds no friendship, while its friends still hold it
//! as an accepted friend. Comparable apps let the friends' side vouch for the friendship; here
//! the friends prove it the way the restore already trusts them: a friend whose restore hint
//! carries a valid holder proof holds this account's restore grant, which only this account's
//! root issues, and only to an accepted contact (`friends`). For each such proven friend that is
//! not a contact here, this device asks for the friend's own invite with a root-signed RELINK
//! (the friend answers only while it still holds this account as an accepted, unblocked friend)
//! and sends it an ordinary friend request. The friend's re-sync (`crate::friend_resync`)
//! answers that request with its acceptance and a copy of this account's own earlier events,
//! so the friendship comes back without a manual re-add.
//!
//! RT-2 (fix 3): a removed friend may still hold an old grant and prove itself, so a proof alone
//! sends nothing. The restore shows "These people answered as your friends"
//! ([`HubApp::restore_answered_friends`]) and re-links only those the person keeps
//! ([`HubApp::decide_restore_answered_friends`]); no answer sends no request.
//!
//! Nothing here marks a friendship accepted: only the friend's signed acceptance does, through
//! the ordinary acceptance path. A request reaches only an account the root once granted, and a
//! friend that no longer holds this account gets nothing it could accept unasked (NOT_HELD).
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use hub_core::{friend::FriendDisplayName, ids::AccountId, wire::ContactState};
use hub_crypto::{DeviceKeyBundle, RootSigningKey};
use hub_net::{IrohEndpoint, IrohEndpointAddr};
use hub_store::LocalIdentity;

use crate::HubApp;

/// How long one re-link, the invite fetch and the request delivery included, may take.
const RELINK_TIMEOUT: Duration = Duration::from_secs(60);

/// The proven friends a restore met before its account was ready, kept for the backup search to
/// re-link once the account network runs. Kept on disk as well as in memory: real-network
/// rank 35 met two friends during the restore, then the app restarted (as it does after the
/// recovery screen) before the search ran, and a friend whose lookup succeeded does not look
/// again for half an hour, so a list kept only in memory lost them.
#[derive(Default)]
pub(crate) struct ProvenHolders {
    held: Mutex<Vec<ProvenHolder>>,
    /// RT-2 (fix 3): woken when the person keeps a holder, so the search re-links it.
    kept: tokio::sync::Notify,
}

/// One holder, its newest proven address, when it was first kept, and what the person chose.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ProvenHolder {
    address: IrohEndpointAddr,
    holder: AccountId,
    since_ms: u64,
    decision: HolderDecision,
}

/// RT-2 (fix 3): what the person chose for a holder that answered as a friend. Only a kept
/// holder is sent a friend request or asked for shared Spaces; no answer sends nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HolderDecision {
    Undecided,
    Keep,
    Skip,
}

impl HolderDecision {
    const fn code(self) -> u8 {
        match self {
            Self::Undecided => 0,
            Self::Keep => 1,
            Self::Skip => 2,
        }
    }

    /// An unknown code reads as undecided: no request without the person's choice.
    const fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Keep,
            2 => Self::Skip,
            _ => Self::Undecided,
        }
    }
}

/// A failed holder is dropped after this long without a settled re-link.
const HOLDER_LIFETIME_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
/// The proven holders file, under the app's data directory.
const PROVEN_HOLDERS_FILE: &str = "restore-proven-holders.bin";

impl ProvenHolders {
    /// Keeps `holder`, reached at `address`; a newer hint for the same holder replaces the
    /// stored address. At most the rendezvous admits. The list is saved under `data_dir` so a
    /// restart before the search keeps it.
    pub(crate) fn note(&self, data_dir: &Path, address: IrohEndpointAddr, holder: AccountId) {
        self.note_at(
            data_dir,
            address,
            holder,
            hub_core::time::unix_now_ms_saturating(),
        );
    }

    /// [`Self::note`] at an explicit time; tests use it for expiry.
    pub(crate) fn note_at(
        &self,
        data_dir: &Path,
        address: IrohEndpointAddr,
        holder: AccountId,
        now_ms: u64,
    ) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let mut holders = merge(&held, load(data_dir));
        if let Some(known) = holders.iter_mut().find(|known| known.holder == holder) {
            known.address = address;
            // A fresh proof starts a fresh seven-day window; only a holder with no settled
            // outcome and no new proof for seven days expires.
            known.since_ms = now_ms;
        } else if holders.len() < super::friends::MAX_RENDEZVOUS_HOLDERS {
            holders.push(ProvenHolder {
                address,
                holder,
                since_ms: now_ms,
                decision: HolderDecision::Undecided,
            });
        }
        *held = holders;
        if let Err(error) = save(data_dir, &held) {
            tracing::debug!(%error, "restore proven holders were not saved");
        }
    }

    /// Every holder kept so far, in memory or saved by an earlier run; the stored list is not
    /// emptied, so a crash mid re-link reads them again. A holder with no settled outcome for
    /// seven days is dropped.
    /// RT-2 (fix 3): a holder the person skipped is not among them.
    pub(crate) fn all(&self, data_dir: &Path) -> Vec<(IrohEndpointAddr, AccountId)> {
        self.current(data_dir)
            .into_iter()
            .filter(|holder| holder.decision != HolderDecision::Skip)
            .map(|holder| (holder.address, holder.holder))
            .collect()
    }

    /// RT-2 (fix 3): the holders the person kept, for the search to re-link.
    pub(crate) fn kept(&self, data_dir: &Path) -> Vec<(IrohEndpointAddr, AccountId)> {
        self.current(data_dir)
            .into_iter()
            .filter(|holder| holder.decision == HolderDecision::Keep)
            .map(|holder| (holder.address, holder.holder))
            .collect()
    }

    /// RT-2 (fix 3): whether the person kept `holder`.
    pub(crate) fn is_kept(&self, data_dir: &Path, holder: AccountId) -> bool {
        self.current(data_dir)
            .iter()
            .any(|known| known.holder == holder && known.decision == HolderDecision::Keep)
    }

    /// RT-2 (fix 3): completes once the person kept a holder since the last wait.
    pub(crate) async fn kept_changed(&self) {
        self.kept.notified().await;
    }

    /// RT-2 (fix 3): the holders the person has not decided on yet, in the order they came.
    pub(crate) fn undecided(&self, data_dir: &Path) -> Vec<AccountId> {
        self.current(data_dir)
            .into_iter()
            .filter(|holder| holder.decision == HolderDecision::Undecided)
            .map(|holder| holder.holder)
            .collect()
    }

    /// RT-2 (fix 3): records the person's choice for each named holder that is kept here.
    /// A kept holder wakes the search ([`Self::kept_changed`]).
    pub(crate) fn decide(&self, data_dir: &Path, keep: &[AccountId], skip: &[AccountId]) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let mut holders = merge(&held, load(data_dir));
        let mut kept = false;
        for known in &mut holders {
            if skip.contains(&known.holder) {
                known.decision = HolderDecision::Skip;
            } else if keep.contains(&known.holder) {
                known.decision = HolderDecision::Keep;
                kept = true;
            }
        }
        *held = holders;
        if let Err(error) = save(data_dir, &held) {
            tracing::debug!(%error, "restore proven holders were not saved");
        }
        drop(held);
        if kept {
            self.kept.notify_one();
        }
    }

    /// Every kept holder, memory and disk merged, without the ones past their lifetime.
    fn current(&self, data_dir: &Path) -> Vec<ProvenHolder> {
        let now_ms = hub_core::time::unix_now_ms_saturating();
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let mut holders = merge(&held, load(data_dir));
        holders.retain(|holder| now_ms.saturating_sub(holder.since_ms) < HOLDER_LIFETIME_MS);
        if let Err(error) = save(data_dir, &holders) {
            tracing::debug!(%error, "restore proven holders were not saved");
        }
        *held = holders.clone();
        holders
    }

    /// Removes `holder` after its re-link settled; a failed one stays for a later search.
    pub(crate) fn remove(&self, data_dir: &Path, holder: AccountId) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let mut holders = merge(&held, load(data_dir));
        holders.retain(|known| known.holder != holder);
        *held = holders;
        if let Err(error) = save(data_dir, &held) {
            tracing::debug!(%error, "restore proven holders were not saved");
        }
    }

    /// Forgets every kept holder: the restore they were met for was abandoned.
    pub(crate) fn clear(&self, data_dir: &Path) {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        discard(data_dir);
    }
}

/// Memory first (its address is the newest) then disk entries it does not already hold. The
/// earliest `since_ms` is kept for an existing holder, and a decision another instance saved
/// for a holder still undecided in memory.
fn merge(memory: &[ProvenHolder], disk: Vec<ProvenHolder>) -> Vec<ProvenHolder> {
    let mut merged = memory.to_vec();
    for holder in disk {
        if let Some(index) = merged.iter().position(|held| held.holder == holder.holder) {
            merged[index].since_ms = merged[index].since_ms.min(holder.since_ms);
            if merged[index].decision == HolderDecision::Undecided {
                merged[index].decision = holder.decision;
            }
        } else if merged.len() < super::friends::MAX_RENDEZVOUS_HOLDERS {
            merged.push(holder);
        }
    }
    merged
}

fn save(data_dir: &Path, holders: &[ProvenHolder]) -> std::io::Result<()> {
    let rows = holders
        .iter()
        .map(|holder| {
            (
                holder.address.clone(),
                holder.holder.into_bytes(),
                holder.since_ms,
                holder.decision.code(),
            )
        })
        .collect::<Vec<_>>();
    let bytes = postcard::to_allocvec(&rows).map_err(std::io::Error::other)?;
    hub_store::data_key::write_document(data_dir, PROVEN_HOLDERS_FILE, &bytes)
}

/// The saved holders; none when the file is missing or unreadable.
fn load(data_dir: &Path) -> Vec<ProvenHolder> {
    hub_store::data_key::read_document(data_dir, PROVEN_HOLDERS_FILE)
        .and_then(|bytes| {
            postcard::from_bytes::<Vec<(IrohEndpointAddr, [u8; 32], u64, u8)>>(&bytes).ok()
        })
        .unwrap_or_default()
        .into_iter()
        .take(super::friends::MAX_RENDEZVOUS_HOLDERS)
        .map(|(address, holder, since_ms, decision)| ProvenHolder {
            address,
            holder: AccountId::from_bytes(holder),
            since_ms,
            decision: HolderDecision::from_code(decision),
        })
        .collect()
}

fn discard(data_dir: &Path) {
    let _ = std::fs::remove_file(data_dir.join(PROVEN_HOLDERS_FILE));
}

/// RT-2 (fix 3): a holder that answered a restore as a friend of the account, for the person
/// to keep (a friend request goes to it) or skip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreAnsweredFriend {
    pub account: AccountId,
    /// The friend's verified profile name, when it is a contact here.
    pub name: Option<String>,
}

impl HubApp {
    /// RT-2 (fix 3): the holders that answered this restore as friends and wait for the
    /// person's choice; nothing is sent to them until then.
    /// A holder that is an accepted friend here already, or one blocked here, is not asked
    /// about.
    pub fn restore_answered_friends(&self) -> Vec<RestoreAnsweredFriend> {
        let Ok(Some(identity)) = self.store().local_identity() else {
            return Vec::new();
        };
        let local = identity.account_id();
        self.account_restore
            .proven_holders
            .undecided(self.store().data_dir())
            .into_iter()
            .filter(|holder| {
                !is_accepted_contact(self, local, *holder) && !is_blocked(self, local, *holder)
            })
            .map(|account| RestoreAnsweredFriend {
                account,
                name: super::backup_search::holder_name(self, identity, account),
            })
            .collect()
    }

    /// RT-2 (fix 3): the person's choice: each holder in `keep` is re-linked, each in `skip`
    /// is never sent anything. A holder in neither keeps waiting.
    pub fn decide_restore_answered_friends(&self, keep: &[AccountId], skip: &[AccountId]) {
        self.account_restore
            .proven_holders
            .decide(self.store().data_dir(), keep, skip);
    }
}

/// What one re-link with a proven friend did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RelinkOutcome {
    /// The friend is already a contact here (accepted, pending or blocked): nothing to do.
    NotNeeded,
    /// The friend no longer holds this account as a friend, or holds no invite.
    NotFriend,
    /// A friend request went to the friend; its re-sync answers it.
    Requested,
    /// The friend's device did not answer, or its invite or the request failed.
    Failed,
    /// RT-2 (fix 3): the person has not kept this holder yet: nothing was sent to it.
    AwaitingChoice,
}

/// How long a failed re-link waits before each next attempt. Real-network rank 35: the friend's
/// device answers the restoring device's backup ask at the same moment, and refuses or drops the
/// re-link's second connection (its per-peer inbound limit); once the ask ended it answers.
const RELINK_RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(3), Duration::from_secs(10)];

/// The wait before re-linking again after `outcome` on the `attempt`-th try (from zero); `None`
/// when the outcome stands: anything but a failure, or the last try.
pub(crate) fn retry_after(outcome: RelinkOutcome, attempt: usize) -> Option<Duration> {
    (outcome == RelinkOutcome::Failed)
        .then(|| RELINK_RETRY_DELAYS.get(attempt).copied())
        .flatten()
}

/// Whether `holder` needs a re-link: no contact row of any state here and no block.
pub(crate) fn needs_relink(app: &HubApp, local: AccountId, holder: AccountId) -> bool {
    if holder == local
        || app
            .account_block(local, holder)
            .is_ok_and(|block| block.is_some())
    {
        return false;
    }
    app.current_view(local).is_ok_and(|view| {
        view.contact(holder).is_none_or(|contact| {
            !matches!(
                contact.state,
                ContactState::ACCEPTED
                    | ContactState::PENDING
                    | ContactState::IGNORED
                    | ContactState::BLOCKED
            )
        })
    })
}

/// Rank 35, path 2: asks the proven friend `holder` at `candidate` for the Spaces it shares
/// with this account and keeps them as candidates (`super::spaces::merge`). Whether the ask is
/// done: answered (with Spaces, with none, or not as a friend), or answered in a way only an
/// older or incompatible build answers, which asking again would not change. `false` asks for
/// a retry: the device did not answer. Each friend is asked once a run.
async fn shared_spaces(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    identity: LocalIdentity,
    root: &RootSigningKey,
    candidate: IrohEndpointAddr,
    holder: AccountId,
) -> bool {
    let state = &app.account_restore.spaces;
    if state.note_asked(holder) {
        return true;
    }
    let asked = tokio::time::timeout(
        RELINK_TIMEOUT,
        crate::account_backup_buddies::fetch_shared_spaces(
            endpoint,
            candidate.clone(),
            root,
            identity.iroh_endpoint_id(),
        ),
    )
    .await;
    let directory = match asked {
        Ok(Ok(Some(directory))) => directory,
        Ok(Ok(None)) => {
            tracing::info!(
                ?holder,
                "restore: a friend shares no Spaces with this account"
            );
            return true;
        }
        Ok(Err(error)) if error.is_from_older_build() => {
            tracing::info!(
                ?holder,
                %error,
                "restore: a friend's device cannot answer a Space ask; not asked again"
            );
            return true;
        }
        Ok(Err(error)) => {
            tracing::info!(?holder, %error, "restore: asking a friend for shared Spaces failed");
            state.forget_asked(holder);
            return false;
        }
        Err(_) => {
            tracing::info!(
                ?holder,
                "restore: asking a friend for shared Spaces timed out"
            );
            state.forget_asked(holder);
            return false;
        }
    };
    let app = Arc::clone(app);
    let _ = tokio::task::spawn_blocking(move || {
        super::spaces::merge(
            &app,
            &directory,
            super::spaces::SpacesSource::Friend(holder),
            Some(&candidate),
        )
    })
    .await;
    true
}

/// Whether `holder` still needs anything of a re-link: not blocked here, and either no
/// contact yet or not asked for its shared Spaces this run. A friend that needs nothing is
/// left alone, and the root is not opened for it.
pub(crate) fn holder_needs_anything(app: &HubApp, local: AccountId, holder: AccountId) -> bool {
    !is_blocked(app, local, holder)
        && (needs_relink(app, local, holder) || !app.account_restore.spaces.was_asked(holder))
}

fn is_blocked(app: &HubApp, local: AccountId, holder: AccountId) -> bool {
    app.account_block(local, holder)
        .is_ok_and(|block| block.is_some())
}

fn is_accepted_contact(app: &HubApp, local: AccountId, holder: AccountId) -> bool {
    app.current_view(local).is_ok_and(|view| {
        view.contact(holder)
            .is_some_and(|contact| contact.state == ContactState::ACCEPTED)
    })
}

/// RT-2 (fix 3): whether `holder` may be sent a friend request or asked for its shared Spaces:
/// the person kept it after the restore, or it is an accepted friend here already. A holder
/// that merely proved it holds a grant (a removed friend still can) gets nothing unasked.
pub(crate) fn may_relink(app: &HubApp, local: AccountId, holder: AccountId) -> bool {
    is_accepted_contact(app, local, holder)
        || app
            .account_restore
            .proven_holders
            .is_kept(app.store().data_dir(), holder)
}

/// Re-links with the proven friend `holder` at `candidate` (see the module doc), after asking
/// it for the Spaces both accounts share (rank 35), which a friend already back as a contact
/// is asked for too. A blocked friend is asked nothing, and a holder the person has not kept
/// ([`may_relink`]) is asked nothing either. A failed Space ask makes the outcome [`RelinkOutcome::Failed`], so it is
/// tried again; the friend request is not sent twice, since a pending contact needs no
/// re-link.
pub(crate) async fn relink_holder(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    identity: LocalIdentity,
    device: &Arc<DeviceKeyBundle>,
    root: &RootSigningKey,
    candidate: IrohEndpointAddr,
    holder: AccountId,
) -> RelinkOutcome {
    let local = identity.account_id();
    if root.account_id() != local || is_blocked(app, local, holder) {
        return RelinkOutcome::NotNeeded;
    }
    if !may_relink(app, local, holder) {
        tracing::info!(
            ?holder,
            "restore: a proven friend waits for the person's choice"
        );
        return RelinkOutcome::AwaitingChoice;
    }
    let spaces = shared_spaces(app, endpoint, identity, root, candidate.clone(), holder).await;
    if !needs_relink(app, local, holder) {
        return if spaces {
            RelinkOutcome::NotNeeded
        } else {
            RelinkOutcome::Failed
        };
    }
    let attempt = async {
        let Some(invite) = crate::account_backup_buddies::fetch_relink_invite(
            endpoint,
            candidate,
            root,
            identity.iroh_endpoint_id(),
            holder,
        )
        .await
        .map_err(|error| tracing::info!(%error, "restore: a friend's invite was not fetched"))?
        else {
            return Ok(RelinkOutcome::NotFriend);
        };
        let peer = crate::friend_code_resolution::import_friend_invite_on_endpoint(
            app, endpoint, local, &invite,
        )
        .await
        .map_err(|error| tracing::info!(%error, "restore: a friend's invite did not import"))?;
        if peer.imported().card().unsigned.account_id != holder {
            return Err(());
        }
        let name = app.short_codes().local_label(local).unwrap_or_default();
        let display_name = FriendDisplayName::new(name).map_err(|_| ())?;
        crate::friend_request_outbound::send_friend_request_on_endpoint(
            app,
            identity,
            endpoint,
            Arc::clone(device),
            peer.imported().card(),
            display_name,
            None,
            hub_core::time::unix_now_ms_saturating(),
        )
        .await
        .map_err(|error| tracing::info!(%error, "restore: the re-link request failed"))?;
        Ok(RelinkOutcome::Requested)
    };
    let outcome = match tokio::time::timeout(RELINK_TIMEOUT, attempt).await {
        Ok(Ok(RelinkOutcome::Requested)) if !spaces => RelinkOutcome::Failed,
        Ok(Ok(outcome)) => outcome,
        Ok(Err(())) | Err(_) => RelinkOutcome::Failed,
    };
    tracing::info!(?holder, ?outcome, "restore: re-link with a proven friend");
    outcome
}

#[cfg(test)]
mod tests {
    use super::{ProvenHolders, RELINK_RETRY_DELAYS, RelinkOutcome, retry_after};

    /// HUNT-sync-backup-10: holders met before a restart stay readable until each re-link
    /// settles; reading them never empties the file, and removing one persists.
    #[test]
    fn proven_holders_survive_a_restart_until_each_settles() {
        let directory = tempfile::tempdir().unwrap();
        let address = |byte: u8| {
            hub_net::IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[byte; 32]).public())
                .with_relay_url("https://eu-1.relay.yappers.io/".parse().unwrap())
        };
        let holder = |byte: u8| hub_core::ids::AccountId::from_bytes([byte; 32]);
        let before = ProvenHolders::default();
        before.note(directory.path(), address(1), holder(11));
        before.note(directory.path(), address(2), holder(12));
        before.note(directory.path(), address(3), holder(11));
        drop(before);

        let restarted = ProvenHolders::default();
        let first_read = restarted.all(directory.path());
        assert_eq!(first_read.len(), 2);
        assert!(
            first_read.iter().any(|(stored, _)| stored == &address(3)),
            "the newer address for a holder is the one kept"
        );
        assert_eq!(
            restarted.all(directory.path()).len(),
            2,
            "reading does not empty the list"
        );
        restarted.remove(directory.path(), holder(11));
        assert_eq!(
            restarted.all(directory.path()),
            vec![(address(2), holder(12))]
        );
        drop(restarted);
        let after = ProvenHolders::default();
        assert_eq!(
            after.all(directory.path()),
            vec![(address(2), holder(12))],
            "a settled holder stays gone after another restart"
        );

        let abandoned = ProvenHolders::default();
        abandoned.note(directory.path(), address(4), holder(14));
        abandoned.clear(directory.path());
        assert!(ProvenHolders::default().all(directory.path()).is_empty());
    }

    /// HUNT-sync-backup-7: a friend met again at a new address (its old one went away) must be
    /// re-linked at the address it just proved, not at the first address ever kept.
    #[test]
    fn a_friends_new_address_replaces_its_stale_proven_one() {
        let directory = tempfile::tempdir().unwrap();
        let holders = ProvenHolders::default();
        let holder = hub_core::ids::AccountId::from_bytes([11; 32]);
        let stale = hub_net::IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[1; 32]).public())
            .with_relay_url("https://eu-1.relay.yappers.io/".parse().unwrap());
        let fresh = hub_net::IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[2; 32]).public())
            .with_relay_url("https://eu-2.relay.yappers.io/".parse().unwrap());
        holders.note(directory.path(), stale, holder);
        holders.note(directory.path(), fresh.clone(), holder);
        assert_eq!(holders.all(directory.path()), vec![(fresh, holder)]);
    }

    /// LOW-2: a second holder saved by another instance never erases the first one on disk,
    /// and removal keeps the union that remains.
    #[test]
    fn a_second_holder_never_erases_the_saved_first_one() {
        let directory = tempfile::tempdir().unwrap();
        let address = |byte: u8| {
            hub_net::IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[byte; 32]).public())
                .with_relay_url("https://eu-1.relay.yappers.io/".parse().unwrap())
        };
        let holder = |byte: u8| hub_core::ids::AccountId::from_bytes([byte; 32]);
        ProvenHolders::default().note(directory.path(), address(1), holder(11));
        ProvenHolders::default().note(directory.path(), address(2), holder(12));
        let restarted = ProvenHolders::default();
        assert_eq!(
            restarted.all(directory.path()),
            vec![(address(1), holder(11)), (address(2), holder(12))]
        );
        restarted.remove(directory.path(), holder(12));
        assert_eq!(
            ProvenHolders::default().all(directory.path()),
            vec![(address(1), holder(11))]
        );
    }

    /// LOW-5: a holder with no settled outcome for seven days is dropped.
    #[test]
    fn a_failed_holder_expires_after_seven_days() {
        let directory = tempfile::tempdir().unwrap();
        let address =
            hub_net::IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[5; 32]).public())
                .with_relay_url("https://eu-1.relay.yappers.io/".parse().unwrap());
        let holder = hub_core::ids::AccountId::from_bytes([15; 32]);
        let now = hub_core::time::unix_now_ms_saturating();
        ProvenHolders::default().note_at(
            directory.path(),
            address,
            holder,
            now.saturating_sub(8 * 24 * 60 * 60 * 1_000),
        );
        assert!(ProvenHolders::default().all(directory.path()).is_empty());
    }

    /// LOW-5: a holder re-proven with a newer address gets a fresh seven-day window instead of
    /// expiring on the old proof's schedule.
    #[test]
    fn a_fresh_proof_restarts_the_seven_day_window() {
        let directory = tempfile::tempdir().unwrap();
        let address = |byte: u8| {
            hub_net::IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[byte; 32]).public())
                .with_relay_url("https://eu-1.relay.yappers.io/".parse().unwrap())
        };
        let holder = hub_core::ids::AccountId::from_bytes([16; 32]);
        let now = hub_core::time::unix_now_ms_saturating();
        ProvenHolders::default().note_at(
            directory.path(),
            address(5),
            holder,
            now.saturating_sub(8 * 24 * 60 * 60 * 1_000),
        );
        ProvenHolders::default().note_at(
            directory.path(),
            address(6),
            holder,
            now.saturating_sub(60 * 60 * 1_000),
        );
        assert_eq!(
            ProvenHolders::default().all(directory.path()),
            vec![(address(6), holder)],
            "the newer proof keeps the holder past the old expiry"
        );
    }

    /// RT-2 (fix 3): the person's choices survive a restart; only undecided holders wait for
    /// one, and a later proof does not undo a choice.
    #[test]
    fn decisions_survive_a_restart_and_only_undecided_holders_are_answered() {
        let directory = tempfile::tempdir().unwrap();
        let address = |byte: u8| {
            hub_net::IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[byte; 32]).public())
                .with_relay_url("https://eu-1.relay.yappers.io/".parse().unwrap())
        };
        let holder = |byte: u8| hub_core::ids::AccountId::from_bytes([byte; 32]);
        let holders = ProvenHolders::default();
        for byte in [21, 22, 23] {
            holders.note(directory.path(), address(byte), holder(byte));
        }
        assert_eq!(
            holders.undecided(directory.path()),
            vec![holder(21), holder(22), holder(23)],
            "a new holder waits for the person"
        );
        holders.decide(directory.path(), &[holder(21)], &[holder(22)]);
        drop(holders);
        let restarted = ProvenHolders::default();
        assert_eq!(restarted.undecided(directory.path()), vec![holder(23)]);
        restarted.note(directory.path(), address(31), holder(21));
        assert_eq!(
            restarted.undecided(directory.path()),
            vec![holder(23)],
            "a fresh proof keeps the choice"
        );
    }

    /// RT-2 (fix 3): a skipped holder is never re-linked, not even after it proves itself
    /// again, and is not shown again.
    #[test]
    fn a_skipped_holder_is_never_relinked_even_when_it_proves_itself_again() {
        let directory = tempfile::tempdir().unwrap();
        let address = |byte: u8| {
            hub_net::IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[byte; 32]).public())
                .with_relay_url("https://eu-1.relay.yappers.io/".parse().unwrap())
        };
        let skipped = hub_core::ids::AccountId::from_bytes([24; 32]);
        let kept = hub_core::ids::AccountId::from_bytes([25; 32]);
        let holders = ProvenHolders::default();
        holders.note(directory.path(), address(1), skipped);
        holders.note(directory.path(), address(2), kept);
        holders.decide(directory.path(), &[kept], &[skipped]);
        holders.note(directory.path(), address(3), skipped);
        assert_eq!(
            ProvenHolders::default().all(directory.path()),
            vec![(address(2), kept)],
            "only the kept holder is re-linked"
        );
        assert!(
            ProvenHolders::default()
                .undecided(directory.path())
                .is_empty()
        );
    }

    /// RT-2 (fix 3): keeping a holder wakes the search to re-link it; a choice that keeps
    /// nobody does not.
    #[tokio::test]
    async fn keeping_a_holder_wakes_the_search() {
        let directory = tempfile::tempdir().unwrap();
        let address =
            hub_net::IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[7; 32]).public())
                .with_relay_url("https://eu-1.relay.yappers.io/".parse().unwrap());
        let holder = hub_core::ids::AccountId::from_bytes([26; 32]);
        let holders = ProvenHolders::default();
        holders.note(directory.path(), address.clone(), holder);
        holders.decide(directory.path(), &[], &[]);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), holders.kept_changed())
                .await
                .is_err(),
            "nobody was kept"
        );
        assert!(holders.kept(directory.path()).is_empty());
        holders.decide(directory.path(), &[holder], &[]);
        tokio::time::timeout(std::time::Duration::from_secs(1), holders.kept_changed())
            .await
            .expect("a kept holder wakes the search");
        assert_eq!(holders.kept(directory.path()), vec![(address, holder)]);
    }

    /// A failed re-link is tried again a bounded twice; any other outcome stands at once.
    #[test]
    fn only_a_failed_relink_is_tried_again_and_only_twice() {
        assert_eq!(
            retry_after(RelinkOutcome::Failed, 0),
            Some(RELINK_RETRY_DELAYS[0])
        );
        assert_eq!(
            retry_after(RelinkOutcome::Failed, 1),
            Some(RELINK_RETRY_DELAYS[1])
        );
        assert_eq!(retry_after(RelinkOutcome::Failed, 2), None);
        for outcome in [
            RelinkOutcome::Requested,
            RelinkOutcome::NotFriend,
            RelinkOutcome::NotNeeded,
            RelinkOutcome::AwaitingChoice,
        ] {
            assert_eq!(retry_after(outcome, 0), None);
        }
    }
}
