//! Bug 2026-10-05 (offline sibling), F5: a DM call ring whose authority the
//! callee holds stale is admitted once a refresh brings that side up to
//! date, and refused when current authority still refuses it or the ring's
//! admission window ends first. Two accounts, each in its own data
//! directory, that accepted each other (the C20 fixture); the refreshes are
//! the app's own local one or a scripted one standing in for the network.

use std::sync::atomic::{AtomicUsize, Ordering};

use hub_core::governance::{GovernanceEnvelope, GovernanceRefs};
use hub_core::wire::AudioSessionNonce;
use hub_net::{IrohSecretKey, live_audio::AudioHandshakeAttempt};

use super::*;
use crate::account_network_runtime::sibling_failover_tests::{
    Identity, Seeded, accept_pair, clock,
};

/// A refresh that counts its calls: the local one rebuilds the callee's own
/// authority and view as the app's does, the peer one runs `on_peer`, which
/// stands in for the network.
struct ScriptedRefresh<'a, F> {
    callee: &'a Identity,
    on_peer: F,
    local: AtomicUsize,
    peer: AtomicUsize,
    /// The device endpoint each peer refresh was asked to dial first.
    dialled: std::sync::Mutex<Vec<Option<IrohEndpointId>>>,
}

impl<'a, F: Fn() + Sync> ScriptedRefresh<'a, F> {
    const fn new(callee: &'a Identity, on_peer: F) -> Self {
        Self {
            callee,
            on_peer,
            local: AtomicUsize::new(0),
            peer: AtomicUsize::new(0),
            dialled: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn local_refreshes(&self) -> usize {
        self.local.load(Ordering::SeqCst)
    }

    fn peer_refreshes(&self) -> usize {
        self.peer.load(Ordering::SeqCst)
    }
}

impl<F: Fn() + Sync> RingAuthorityRefresh for ScriptedRefresh<'_, F> {
    fn refresh_local(&self) -> impl Future<Output = RefreshOutcome> + Send {
        self.local.fetch_add(1, Ordering::SeqCst);
        let refreshed = refresh_local_authority(&self.callee.app, self.callee.root.account_id());
        std::future::ready(if refreshed {
            RefreshOutcome::Done
        } else {
            RefreshOutcome::Failed
        })
    }

    fn refresh_peer(&self, peer: RingPeer) -> impl Future<Output = RefreshOutcome> + Send {
        self.peer.fetch_add(1, Ordering::SeqCst);
        self.dialled.lock().unwrap().push(peer.endpoint_id);
        (self.on_peer)();
        std::future::ready(RefreshOutcome::Done)
    }
}

fn identity(label: &str, marker: u8) -> Identity {
    let device = DeviceKeyBundle::generate(1, &mut Seeded::new(&format!("{label}-device")))
        .expect("generate the device");
    Identity::new(
        label,
        Arc::new(device),
        IrohSecretKey::from_bytes(&[marker; 32]),
    )
}

/// A caller and a callee that accepted each other, each holding the other's
/// current card.
fn contacts(label: &str, marker: u8) -> (Identity, Identity) {
    let caller = identity(&format!("{label}-caller"), marker);
    let callee = identity(&format!("{label}-callee"), marker + 1);
    let callee_card = callee.card(&callee.device, callee.endpoint(), None);
    accept_pair(&caller, &callee, &callee_card);
    import_card(&caller, &callee);
    import_card(&callee, &caller);
    (caller, callee)
}

/// `holder` imports `account`'s card as `account`'s governance stands now.
fn import_card(holder: &Identity, account: &Identity) {
    holder
        .app
        .import_contact_hub_card(
            holder.root.account_id(),
            &account.card(&account.device, account.endpoint(), None),
        )
        .expect("import the current card");
}

/// `account`'s root authorizes `device`, its next governance record.
fn authorize(account: &Identity, device: &DeviceKeyBundle, marker: u8) -> GovernanceEnvelope {
    let current = account.authority();
    let manifest = &current.manifest().id_body;
    account
        .root
        .authorize_device(
            device,
            IrohEndpointId::from_bytes([marker; 32]),
            GovernanceRefs::new(manifest.governance_heads.as_slice().to_vec()).unwrap(),
            1,
        )
        .expect("authorize the device")
}

fn device(label: &str) -> Arc<DeviceKeyBundle> {
    Arc::new(DeviceKeyBundle::generate(1, &mut Seeded::new(label)).expect("generate the device"))
}

/// The parameters `caller`'s `device` rings `callee`'s device with, stamped
/// at `accepted_at_ms`, as the caller derives them from what it holds now.
fn ring_from(
    caller: &Identity,
    device: &DeviceKeyBundle,
    callee: &Identity,
    accepted_at_ms: u64,
) -> AudioSessionParameters {
    let Ok(snapshot) = load_ring_snapshot(
        &caller.app,
        caller.root.account_id(),
        device,
        callee.root.account_id(),
        (callee.device.device_id(), callee.device.generation()),
    ) else {
        panic!("the caller holds the ring's authority");
    };
    let secret = AudioAdmissionSecret::from_bytes([31; 32]);
    ring_parameters(
        snapshot.local(),
        snapshot.peer(),
        RingTerms {
            call_id: AudioSessionId::from_bytes([32; 16]),
            offer_packet_id: PacketId::from_bytes([33; 32]),
            admission_capability_id: derive_audio_admission_capability_id(&secret),
            transport_epoch: 7,
            accepted_at_ms,
            max_duration_ms: AUDIO_AUTHORING_MAX_DURATION_MS,
        },
    )
    .expect("the ring's deadline fits")
}

/// The callee's single check, without refreshing.
fn admits_now(callee: &Identity, parameters: AudioSessionParameters) -> bool {
    admit_ring(
        &callee.app,
        callee.root.account_id(),
        &callee.device,
        parameters,
    )
    .is_ok()
}

async fn admit(
    callee: &Identity,
    parameters: AudioSessionParameters,
    refresh: &impl RingAuthorityRefresh,
) -> Result<RingSnapshot, AudioHandshakeError> {
    admit_ring_refreshing(
        &callee.app,
        callee.root.account_id(),
        &callee.device,
        parameters.offerer.endpoint_id,
        parameters,
        refresh,
    )
    .await
}

/// Hostile audit of land/c2: a stranger's hello naming a contact's device,
/// from a transport endpoint other than the offerer endpoint it claims,
/// triggers no refresh and no dial; one claiming its own endpoint for the
/// contact's device is never dialled: a refresh asks only the endpoint this
/// device stored for that device.
#[tokio::test]
async fn a_stranger_hello_naming_a_contact_triggers_no_refresh_and_no_dial() {
    let (caller, callee) = contacts("stranger-ring", 241);
    let sibling = device("stranger-ring-sibling");
    caller.append(&authorize(&caller, &sibling, 245));
    callee
        .app
        .store()
        .peer_governance()
        .merge_verified_closure(
            callee.root.account_id(),
            caller.root.account_id(),
            caller.authority().operations(),
        )
        .expect("merge the caller's governance");
    let parameters = ring_from(&caller, &caller.device, &callee, clock());
    let stranger = IrohEndpointId::from_bytes([0xee; 32]);
    let refresh = ScriptedRefresh::new(&callee, || {});
    let refused = admit_ring_refreshing(
        &callee.app,
        callee.root.account_id(),
        &callee.device,
        stranger,
        parameters,
        &refresh,
    )
    .await;
    assert!(matches!(
        refused,
        Err(AudioHandshakeError::EndpointOrRoleMismatch)
    ));
    assert_eq!(refresh.peer_refreshes() + refresh.local_refreshes(), 0);

    let mut claimed = parameters;
    claimed.offerer.endpoint_id = stranger;
    let _ = admit_ring_refreshing(
        &callee.app,
        callee.root.account_id(),
        &callee.device,
        stranger,
        claimed,
        &refresh,
    )
    .await;
    assert!(
        refresh
            .dialled
            .lock()
            .unwrap()
            .iter()
            .all(|dialled| *dialled != Some(stranger)),
        "the hello's endpoint is never dialled"
    );
}

/// The callee's own governance moved on -- a sibling paired, as account
/// sync leaves it -- without its authority or account view rebuilt, while
/// the caller already rings against the callee's new manifest. The callee
/// refuses at first, then admits once its own refresh rebuilt both.
#[tokio::test]
async fn offline_sibling_a_callee_with_a_stale_own_view_admits_after_the_refresh() {
    let (caller, callee) = contacts("offline-sibling-ring-own", 201);
    let sibling = device("offline-sibling-ring-own-sibling");
    let paired = authorize(&callee, &sibling, 205);
    callee
        .app
        .store()
        .governance()
        .append(&paired, paired.unsigned.id_body.parents.as_slice())
        .expect("store the sibling's pairing");
    import_card(&caller, &callee);
    let parameters = ring_from(&caller, &caller.device, &callee, clock());
    assert!(!admits_now(&callee, parameters), "the own view is stale");

    let refresh = ScriptedRefresh::new(&callee, || {});
    let admitted = admit(&callee, parameters, &refresh).await;
    assert!(admitted.is_ok(), "{:?}", admitted.err());
    assert_eq!(refresh.local_refreshes(), 1);
    assert_eq!(refresh.peer_refreshes(), 0);
}

/// The callee learned the caller's newer governance but not its card, so
/// the caller's destination does not match its authority. The callee
/// refreshes the caller's side once and admits.
#[tokio::test]
async fn offline_sibling_a_caller_destination_needing_refresh_admits_after_the_contact_refresh() {
    let (caller, callee) = contacts("offline-sibling-ring-peer", 211);
    let sibling = device("offline-sibling-ring-peer-sibling");
    caller.append(&authorize(&caller, &sibling, 215));
    callee
        .app
        .store()
        .peer_governance()
        .merge_verified_closure(
            callee.root.account_id(),
            caller.root.account_id(),
            caller.authority().operations(),
        )
        .expect("merge the caller's governance");
    let parameters = ring_from(&caller, &caller.device, &callee, clock());
    assert!(
        !admits_now(&callee, parameters),
        "the caller's destination needs a refresh"
    );

    let refresh = ScriptedRefresh::new(&callee, || import_card(&callee, &caller));
    let admitted = admit(&callee, parameters, &refresh).await;
    assert!(admitted.is_ok(), "{:?}", admitted.err());
    assert_eq!(refresh.peer_refreshes(), 1);
    assert_eq!(refresh.local_refreshes(), 0);
}

/// A ring from a caller device its account revoked since stays refused:
/// the refresh changes nothing, and admission gives up at the window's end.
#[tokio::test(start_paused = true)]
async fn offline_sibling_a_revoked_caller_device_is_still_refused() {
    let (caller, callee) = contacts("offline-sibling-ring-revoked", 221);
    let second = device("offline-sibling-ring-revoked-second");
    let paired = authorize(&caller, &second, 225);
    caller.append(&paired);
    import_card(&callee, &caller);
    let parameters = ring_from(&caller, &second, &callee, clock());
    let revoked = caller
        .root
        .revoke_device(
            second.device_id(),
            second.generation(),
            0,
            None,
            GovernanceRefs::new(vec![paired.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .expect("revoke the second device");
    caller.append(&revoked);
    import_card(&callee, &caller);

    let refresh = ScriptedRefresh::new(&callee, || import_card(&callee, &caller));
    let started = Instant::now();
    let refused = admit(&callee, parameters, &refresh).await;
    assert!(refused.is_err(), "a revoked device never rings");
    assert_eq!(refresh.peer_refreshes(), 1, "one refresh per stale side");
    assert_eq!(refresh.local_refreshes(), 0);
    assert!(started.elapsed() <= Duration::from_millis(RING_REFRESH_WINDOW_MS));
}

/// A ring near the end of its admission window retries only until that
/// window ends, not for the whole retry window.
#[tokio::test(start_paused = true)]
async fn offline_sibling_the_retry_never_outlasts_the_ring() {
    let now = clock();
    assert_eq!(
        ring_retry_deadline_ms(now, now),
        now + RING_REFRESH_WINDOW_MS
    );
    assert_eq!(
        ring_retry_deadline_ms(now, now - ALLOWED_CLOCK_SKEW_MS + 2_000),
        now + 2_000
    );

    let (caller, callee) = contacts("offline-sibling-ring-expiry", 231);
    let sibling = device("offline-sibling-ring-expiry-sibling");
    caller.append(&authorize(&caller, &sibling, 235));
    callee
        .app
        .store()
        .peer_governance()
        .merge_verified_closure(
            callee.root.account_id(),
            caller.root.account_id(),
            caller.authority().operations(),
        )
        .expect("merge the caller's governance");
    let window_left_ms = 2_000;
    let parameters = ring_from(
        &caller,
        &caller.device,
        &callee,
        clock() - ALLOWED_CLOCK_SKEW_MS + window_left_ms,
    );

    // The refresh never brings the caller's card, so every check fails.
    let refresh = ScriptedRefresh::new(&callee, || {});
    let started = Instant::now();
    let refused = admit(&callee, parameters, &refresh).await;
    assert!(refused.is_err());
    assert_eq!(refresh.peer_refreshes(), 1);
    assert!(
        started.elapsed() <= Duration::from_millis(window_left_ms),
        "retried for {:?}",
        started.elapsed()
    );
}

/// The ring this build authors keeps the 24-hour product cap even though the
/// signed wire ceiling is seven days.
#[test]
fn a_ring_is_authored_with_the_24_hour_product_cap() {
    let (caller, callee) = contacts("ring-authoring-cap", 171);
    let now = clock();
    let parameters = ring_from(&caller, &caller.device, &callee, now);
    assert_eq!(
        parameters.context.max_duration_ms,
        AUDIO_AUTHORING_MAX_DURATION_MS
    );
    assert_eq!(
        parameters.absolute_deadline_ms,
        now + AUDIO_AUTHORING_MAX_DURATION_MS
    );
}

/// The callee rebuilds a peer's ring from the incoming signed lifetime, not
/// its own authoring value: three days is accepted, eight days is over the
/// wire ceiling and refused.
#[test]
fn a_peers_three_day_ring_is_accepted_and_eight_days_is_refused() {
    let (caller, callee) = contacts("ring-peer-duration", 161);
    let mut parameters = ring_from(&caller, &caller.device, &callee, clock());
    parameters.context.max_duration_ms = 3 * 86_400_000;
    parameters.absolute_deadline_ms =
        parameters.accepted_at_ms + parameters.context.max_duration_ms;
    assert!(admits_now(&callee, parameters));

    parameters.context.max_duration_ms = 8 * 86_400_000;
    parameters.absolute_deadline_ms =
        parameters.accepted_at_ms + parameters.context.max_duration_ms;
    assert!(!admits_now(&callee, parameters));
}

#[test]
fn offline_sibling_own_refresh_runs_once_per_account_per_interval() {
    let gate = RefreshGate::new();
    let start = std::time::Instant::now();
    let first = AccountId::from_bytes([1; 32]);
    let second = AccountId::from_bytes([2; 32]);
    assert!(gate.admit(first, start));
    assert!(
        !gate.admit(first, start + Duration::from_secs(1)),
        "a ring storm shares one rebuild"
    );
    assert!(
        gate.admit(second, start + Duration::from_secs(1)),
        "accounts are independent"
    );
    assert!(gate.admit(first, start + LOCAL_REFRESH_INTERVAL));
}

#[tokio::test]
async fn incoming_ring_replay_guard_covers_the_full_admission_window() {
    let (caller, callee) = contacts("ring-replay-window", 181);
    let now_ms = clock();
    for accepted_at_ms in [now_ms, now_ms + ALLOWED_CLOCK_SKEW_MS - 1_000] {
        let parameters = ring_from(&caller, &caller.device, &callee, accepted_at_ms);
        let hello = AudioSessionHello {
            ext: Default::default(),
            version: WireVersion::new(),
            role: HandshakeRole::INITIATOR,
            parameters,
            connection_nonce: AudioSessionNonce::from_bytes([1; 32]),
        };
        let (_, mut attempt) = ring_responder(
            Arc::clone(&callee.app),
            None,
            callee.root.account_id(),
            Arc::clone(&callee.device),
            AuthenticatedTransportPeer::from_endpoint_id(caller.endpoint()),
            &hello,
        )
        .await
        .unwrap();
        attempt.commit(now_ms).unwrap();
        assert_eq!(
            attempt.replay_deadline_ms(),
            accepted_at_ms + ALLOWED_CLOCK_SKEW_MS
        );
        assert!(attempt.replay_deadline_ms() < parameters.absolute_deadline_ms);
    }
    let expired = ring_from(
        &caller,
        &caller.device,
        &callee,
        now_ms - ALLOWED_CLOCK_SKEW_MS - 1,
    );
    assert!(!admits_now(&callee, expired));
}
