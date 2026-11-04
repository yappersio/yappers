//! Test-only hook points on the friend and relationship-publication paths, kept out of the
//! production files: each production site holds one `#[cfg(test)]` line that fires its point.
//!
//! A hook armed for this thread ([`Here`]) runs once when this thread next reaches its point. A
//! keyed hook ([`Keyed`]) runs once when any thread reaches its point for its key (a packet, an
//! account, an app): tests run in parallel, each on its own keys, so one never takes another's.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    sync::{Mutex, OnceLock, PoisonError},
};

use hub_core::ids::{AccountId, PacketId};

use crate::HubApp;

/// Points a hook armed on this thread runs at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Here {
    /// A friend operation passes between two of its reads of the view: an acceptance between
    /// its reservation and its read of the request, a removal between its check for friendships
    /// and the removal's own read of them.
    BetweenReads,
    /// A friend operation starts waiting for a relationship publication in flight.
    BeforePublicationWait,
    /// A private decision was durably published, before its view is rebuilt.
    AfterDecisionPublish,
    /// A published marker's own account view fails to publish, as an unrelated permanent error.
    UnrelatedAccountViewFailure,
    /// One prepared request document write loses its publication CAS before committing.
    RequestPublicationRace,
}

/// Points a keyed hook runs at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Keyed {
    /// A packet's live relationship publication fails (keyed by packet).
    LivePublicationFails,
    /// Staged recovery, before the growth view is prepared (keyed by packet).
    RecoveryBeforePublish,
    /// Staged recovery, after the growth admission, before the write consumes it (packet).
    RecoveryAfterGrowthAdmission,
    /// The store recovery worker's next marker page fails (keyed by account).
    StoreRecoveryPageFails,
    /// A generic friend packet is about to be enqueued (keyed by app).
    BeforeGenericEnqueue,
    /// A signed relationship decision is prepared, before its atomic writer.
    BeforeDecisionEnqueue,
    /// A friend request/decision growth proof is ready, before its writer (keyed by app).
    BeforeFriendControlCommit,
    /// A friend packet ingress is about to hand the packet to the store (keyed by app).
    BeforeStoreReceive,
}

type HereHook = Box<dyn FnOnce()>;
pub(crate) type KeyedHook = Box<dyn FnOnce(&HubApp) + Send>;

thread_local! {
    static HERE: RefCell<BTreeMap<Here, HereHook>> = const { RefCell::new(BTreeMap::new()) };
}

#[expect(
    clippy::type_complexity,
    reason = "Fixture hooks are isolated by hook kind and exact account fingerprint."
)]
static KEYED: OnceLock<Mutex<BTreeMap<(Keyed, [u8; 32]), KeyedHook>>> = OnceLock::new();

/// Arms `hook` to run once when this thread next reaches `point`.
pub(crate) fn arm_here(point: Here, hook: HereHook) {
    HERE.with(|hooks| hooks.borrow_mut().insert(point, hook));
}

/// Disarms `point` on this thread.
pub(crate) fn disarm_here(point: Here) {
    HERE.with(|hooks| hooks.borrow_mut().remove(&point));
}

/// This thread reached `point`: runs its hook, if armed; whether one was.
pub(crate) fn here(point: Here) -> bool {
    let hook = HERE.with(|hooks| hooks.borrow_mut().remove(&point));
    hook.map(|hook| hook()).is_some()
}

/// Arms `hook` to run once when any thread next reaches `point` for `key`.
pub(crate) fn arm(point: Keyed, key: [u8; 32], hook: KeyedHook) {
    keyed().insert((point, key), hook);
}

/// A thread reached `point` for `key`: runs its hook, if armed, outside the registry's lock (a
/// hook may arm the next one); whether one was.
pub(crate) fn reached(point: Keyed, key: [u8; 32], app: &HubApp) -> bool {
    let hook = keyed().remove(&(point, key));
    hook.map(|hook| hook(app)).is_some()
}

fn keyed() -> std::sync::MutexGuard<'static, BTreeMap<(Keyed, [u8; 32]), KeyedHook>> {
    KEYED
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn packet(packet_id: PacketId) -> [u8; 32] {
    *packet_id.as_bytes()
}

pub(crate) fn account(account_id: AccountId) -> [u8; 32] {
    *account_id.as_bytes()
}

pub(crate) fn app(app: &HubApp) -> [u8; 32] {
    let mut key = [0; 32];
    key[..size_of::<usize>()].copy_from_slice(&(app as *const HubApp as usize).to_le_bytes());
    key
}

/// `packet_id`'s next live publication fails.
pub(crate) fn fail_next_live_publication(packet_id: PacketId) {
    arm(
        Keyed::LivePublicationFails,
        packet(packet_id),
        Box::new(|_| {}),
    );
}

/// `local_account`'s next store recovery page fails.
pub(crate) fn fail_next_store_recovery_page(local_account: AccountId) {
    arm(
        Keyed::StoreRecoveryPageFails,
        account(local_account),
        Box::new(|_| {}),
    );
}

/// Runs `hook` once, before `app`'s next generic friend packet is enqueued.
pub(crate) fn set_before_generic_enqueue_hook(app_ref: &HubApp, hook: KeyedHook) {
    arm(Keyed::BeforeGenericEnqueue, app(app_ref), hook);
}

/// Runs `hook` once, before `app`'s next friend packet reaches the store.
pub(crate) fn set_before_store_receive_hook(
    app_ref: &HubApp,
    hook: impl FnOnce() + Send + 'static,
) {
    arm(
        Keyed::BeforeStoreReceive,
        app(app_ref),
        Box::new(move |_| hook()),
    );
}

/// Runs `hook` once at `point` of `packet_id`'s staged recovery.
pub(crate) fn set_recovery_hook(
    packet_id: PacketId,
    point: Keyed,
    hook: Box<dyn FnOnce() + Send + 'static>,
) {
    arm(point, packet(packet_id), Box::new(move |_| hook()));
}

/// Runs `hook` once, on this thread, when a friend operation next starts waiting for a
/// relationship publication in flight.
pub(crate) fn set_before_publication_wait_hook(hook: Box<dyn FnOnce()>) {
    arm_here(Here::BeforePublicationWait, hook);
}

/// Runs `hook` once, on this thread, when a friend operation next passes between two of its
/// reads of the view.
pub(crate) fn set_between_reads_hook(hook: Box<dyn FnOnce()>) {
    arm_here(Here::BetweenReads, hook);
}

/// Runs `hook` once, on this thread, right after the next private decision is durably
/// published and before its view is rebuilt.
pub(crate) fn set_after_decision_publish_hook(hook: Box<dyn FnOnce()>) {
    arm_here(Here::AfterDecisionPublish, hook);
}

/// While `fail` holds, this thread's next published marker's view fails to publish.
pub(crate) fn set_force_unrelated_account_view_failure(fail: bool) {
    if fail {
        arm_here(Here::UnrelatedAccountViewFailure, Box::new(|| {}));
    } else {
        disarm_here(Here::UnrelatedAccountViewFailure);
    }
}

/// Runs `hook` once before `packet_id`'s staged recovery prepares its growth view.
pub(crate) fn set_recovery_before_publish_hook(
    packet_id: PacketId,
    hook: Box<dyn FnOnce() + Send + 'static>,
) {
    set_recovery_hook(packet_id, Keyed::RecoveryBeforePublish, hook);
}
