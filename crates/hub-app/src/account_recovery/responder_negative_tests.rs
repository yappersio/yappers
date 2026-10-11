//! AS-7 row 3, TH-14 (`docs/design/protocol-guarantees.md`): the account-recovery
//! responders refuse a malicious claimant with no effect. Over real `LocalOnly`
//! endpoints, a client that holds the account's recovery material (or not) speaks
//! `/hub/account-recovery/1` and `/2` to a seeded device's protocol server: a probe
//! proved with the wrong capability, a probe naming another endpoint than its TLS
//! peer, a claim whose AUTHORIZE names another endpoint than its TLS peer, a claim
//! carrying an operation without a valid root signature, and (`/2`) a claim header
//! declaring more operations than the paging cap. Each exchange ends without the responder's answer, and the
//! responder's governance is unchanged.

use std::time::Duration;

use hub_core::{
    ids::GovernanceOpId,
    recovery::{
        RecoveryAuthorityHeads, RecoveryClaimHeader, RecoveryClaimHeaderBody, RecoveryHeaderExt,
        recovery_chain_commitment,
    },
    wire::{Ed25519Signature, RecoveryCapability},
};
use hub_crypto::{AccountMnemonic, create_recovery_claim_header_fields_proof};
use hub_net::{EndpointConfig, EndpointMode, read_wire_body, write_wire_body};
use iroh::SecretKey;

use super::*;
use crate::{AccountProtocolServer, InitialVaultProtector};

const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(30);

/// A seeded responder serving recovery, and a claimant device of the same account.
struct Accounts {
    _directories: [tempfile::TempDir; 2],
    responder: Arc<HubApp>,
    responder_server: AccountProtocolServer,
    claimant: Arc<HubApp>,
    claimant_server: AccountProtocolServer,
    claimant_context: AccountRecoveryContext,
}

impl Accounts {
    async fn new() -> Self {
        let directories = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let responder = Arc::new(HubApp::open(Some(directories[0].path())).unwrap());
        let claimant = Arc::new(HubApp::open(Some(directories[1].path())).unwrap());
        // A fresh account each: tests running at once never share an identity.
        let mnemonic = AccountMnemonic::generate(&mut hub_crypto::OsEntropy).unwrap();
        let words = mnemonic.expose_words().to_string();
        for app in [&responder, &claimant] {
            app.create_seeded_account_fixture(&words, InitialVaultProtector::WindowsUser)
                .unwrap();
        }
        let material = mnemonic.derive_recovery_material().unwrap();
        let claimant_context = AccountRecoveryContext::load(&claimant, material).unwrap();
        let responder_server =
            AccountProtocolServer::start(Arc::clone(&responder), EndpointMode::LocalOnly)
                .await
                .unwrap();
        let claimant_server =
            AccountProtocolServer::start(Arc::clone(&claimant), EndpointMode::LocalOnly)
                .await
                .unwrap();
        Self {
            _directories: directories,
            responder,
            responder_server,
            claimant,
            claimant_server,
            claimant_context,
        }
    }

    fn frontiers(&self) -> [Vec<GovernanceOpId>; 2] {
        let account_id = self.claimant_context.account_id;
        [&self.responder, &self.claimant].map(|app| {
            app.store()
                .governance()
                .frontier(account_id)
                .unwrap()
                .into_iter()
                .collect()
        })
    }

    fn claimant_endpoint_id(&self) -> IrohEndpointId {
        IrohEndpointId::from_bytes(*self.claimant_server.endpoint().id().as_bytes())
    }

    async fn shutdown(self) {
        self.responder_server.shutdown().await.unwrap();
        self.claimant_server.shutdown().await.unwrap();
    }
}

/// An endpoint the claimant's account never authorized.
async fn stranger_endpoint() -> IrohEndpoint {
    EndpointConfig::new(SecretKey::from_bytes(&[0xa7; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap()
}

/// The claimant's context with its first operation's root signature broken.
fn unsigned_context(context: &AccountRecoveryContext) -> AccountRecoveryContext {
    let mut tampered = context.clone();
    let mut signature = *tampered.governance[0].root_signature.as_bytes();
    signature[0] ^= 0xff;
    tampered.governance[0].root_signature = Ed25519Signature::from_bytes(signature);
    tampered
}

/// `/1`: sends `probe`, then -- when the responder answers -- `claim` for its
/// nonce, and reports whether the responder ended the exchange cleanly.
async fn legacy_exchange(
    from: &IrohEndpoint,
    to: IrohEndpointAddr,
    probe: RecoveryProbe,
    claim: impl FnOnce(IrohEndpointId, [u8; 32]) -> RecoveryClaim,
) -> bool {
    let limits = ProtocolLimits::for_protocol(HubProtocol::AccountRecovery);
    let connection = HubDialer::new(HubProtocol::AccountRecovery)
        .connect(from, to)
        .await
        .unwrap();
    let local = IrohEndpointId::from_bytes(*from.id().as_bytes());
    let mut stream = connection.open_bi().await.unwrap();
    let nonce = probe.body.nonce;
    write_wire_body(stream.send_mut(), &probe, limits.frame_write_timeout)
        .await
        .unwrap();
    let answered: Result<RecoveryClaim, _> =
        read_wire_body(stream.recv_mut(), limits.frame_read_timeout).await;
    if answered.is_err() {
        return false;
    }
    if write_wire_body(
        stream.send_mut(),
        &claim(local, nonce),
        limits.frame_write_timeout,
    )
    .await
    .is_err()
        || stream.finish_request().is_err()
    {
        return false;
    }
    stream.require_response_end(EXCHANGE_TIMEOUT).await.is_ok()
}

/// What a malicious `/2` client sends after reading the responder's claim.
enum PagedClaim<'a> {
    /// The context's chain, paged honestly.
    Chain(&'a AccountRecoveryContext),
    /// A properly proved header for the context's chain, then re-encoded to
    /// declare one operation over the paging cap -- which no honest encoder
    /// writes, so its bytes are the canonical layout written by hand.
    OverCap(&'a AccountRecoveryContext),
}

/// `/2`: runs the claimant's side of the exchange as `recover_from_endpoint`
/// does -- `probe`, the responder's claim, `claim`, then both ancestry phases for
/// `app` -- and reports whether the responder ended the exchange cleanly.
async fn paged_exchange(
    app: &HubApp,
    from: &IrohEndpoint,
    to: IrohEndpointAddr,
    probe: RecoveryProbe,
    honest: &AccountRecoveryContext,
    claim: PagedClaim<'_>,
) -> bool {
    let limits = ProtocolLimits::for_protocol(HubProtocol::AccountRecoveryPaged);
    let connection = HubDialer::new(HubProtocol::AccountRecoveryPaged)
        .connect(from, to)
        .await
        .unwrap();
    let local = IrohEndpointId::from_bytes(*from.id().as_bytes());
    let remote = IrohEndpointId::from_bytes(*connection.remote_id().as_bytes());
    let mut stream = connection.open_bi().await.unwrap();
    let mut budget = paging::ExchangeBudget::new(&connection).unwrap();
    let nonce = probe.body.nonce;
    budget.io.write(stream.send_mut(), &probe).await.unwrap();
    let Ok(mut response) = paging::receive_claim(
        &mut stream,
        &mut budget,
        honest,
        RecoveryClaimKind::Response,
        remote,
        nonce,
    )
    .await
    else {
        return false;
    };
    let sent = match claim {
        PagedClaim::Chain(context) => paging::send_claim(
            &mut stream,
            &mut budget,
            context,
            RecoveryClaimKind::Request,
            local,
            nonce,
        )
        .await
        .is_ok(),
        PagedClaim::OverCap(context) => {
            let operations = &context.governance;
            let (chain_digest, aggregate_bytes) = recovery_chain_commitment(operations).unwrap();
            let body = RecoveryClaimHeaderBody {
                version: WireVersion::new(),
                kind: RecoveryClaimKind::Request,
                account_id: context.account_id,
                topic_id: context.material.topic_id(),
                device_id: context.device_id,
                device_generation: context.device_generation,
                endpoint_id: local,
                nonce,
                operation_count: u32::try_from(operations.len()).unwrap(),
                aggregate_bytes,
                chain_digest,
            };
            let ext = RecoveryHeaderExt {
                authority_heads: Some(
                    RecoveryAuthorityHeads::new(context.authority_heads.clone()).unwrap(),
                ),
                ..RecoveryHeaderExt::default()
            };
            let capability = context.material.capability();
            let proof = create_recovery_claim_header_fields_proof(capability, &body, &ext).unwrap();
            let mut header = RecoveryClaimHeader { body, proof, ext };
            // The hand-written layout is the canonical one for a valid header.
            assert_eq!(
                postcard::to_allocvec(&header).unwrap(),
                hub_core::codec::encode_canonical_body(&header).unwrap()
            );
            header.body.operation_count =
                u32::try_from(hub_core::recovery::MAX_RECOVERY_CHAIN_OPERATIONS + 1).unwrap();
            let frame = hub_core::frame::encode_frame(
                hub_core::message::MessageType::AccountRecovery,
                &postcard::to_allocvec(&header).unwrap(),
            )
            .unwrap();
            stream.send_mut().write_all(&frame).await.is_ok()
        }
    };
    if !sent
        || paging::request_ancestry(
            &mut stream,
            &mut budget,
            app,
            honest,
            &mut response,
            local,
            remote,
        )
        .await
        .is_err()
        || paging::serve_ancestry(&mut stream, &mut budget, app, honest, local, remote, nonce)
            .await
            .is_err()
        || stream.finish_request().is_err()
    {
        return false;
    }
    // A responder that refused never ends its response cleanly.
    tokio::time::timeout(
        EXCHANGE_TIMEOUT,
        stream.require_response_end(limits.frame_read_timeout),
    )
    .await
    .is_ok_and(|ended| ended.is_ok())
}

/// A probe for `endpoint`, proved with `capability`.
fn probe_with(
    context: &AccountRecoveryContext,
    endpoint: IrohEndpointId,
    capability: RecoveryCapability,
) -> RecoveryProbe {
    let body = RecoveryProbeBody {
        version: WireVersion::new(),
        topic_id: context.material.topic_id(),
        endpoint_id: endpoint,
        nonce: [0x3c; 32],
    };
    let proof = create_recovery_probe_proof(capability, &body).unwrap();
    RecoveryProbe { body, proof }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_probes_with_a_bad_mac_or_a_foreign_endpoint_are_refused_without_effect() {
    let accounts = Accounts::new().await;
    let before = accounts.frontiers();
    let context = &accounts.claimant_context;
    let from = accounts.claimant_server.endpoint();
    let to = accounts.responder_server.endpoint_addr();
    let own = accounts.claimant_endpoint_id();
    let foreign = IrohEndpointId::from_bytes([0x42; 32]);
    let wrong_capability = RecoveryCapability::from_bytes([0x55; 32]);
    let good_capability = context.material.capability();
    let honest_claim = |local: IrohEndpointId, nonce: [u8; 32]| {
        context
            .claim(RecoveryClaimKind::Request, local, nonce)
            .unwrap()
    };

    for (case, probe) in [
        ("bad MAC", probe_with(context, own, wrong_capability)),
        (
            "foreign endpoint",
            probe_with(context, foreign, good_capability),
        ),
    ] {
        assert!(
            !legacy_exchange(from, to.clone(), probe.clone(), honest_claim).await,
            "/1 refuses a probe with a {case}"
        );
        assert!(
            !paged_exchange(
                &accounts.claimant,
                from,
                to.clone(),
                probe,
                context,
                PagedClaim::Chain(context)
            )
            .await,
            "/2 refuses a probe with a {case}"
        );
        assert_eq!(accounts.frontiers(), before, "a {case} probe has no effect");
    }
    accounts.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_claims_with_a_foreign_authorize_endpoint_or_no_root_signature_are_refused() {
    let accounts = Accounts::new().await;
    let before = accounts.frontiers();
    let context = &accounts.claimant_context;
    let to = accounts.responder_server.endpoint_addr();
    let good_capability = context.material.capability();

    // The claimant's own AUTHORIZE names its server's endpoint, not this one.
    let stranger = stranger_endpoint().await;
    let stranger_id = IrohEndpointId::from_bytes(*stranger.id().as_bytes());
    let probe = probe_with(context, stranger_id, good_capability);
    let claim = |local: IrohEndpointId, nonce: [u8; 32]| {
        context
            .claim(RecoveryClaimKind::Request, local, nonce)
            .unwrap()
    };
    assert!(
        !legacy_exchange(&stranger, to.clone(), probe.clone(), claim).await,
        "/1 refuses a claim whose AUTHORIZE endpoint is not its TLS peer"
    );
    assert!(
        !paged_exchange(
            &accounts.claimant,
            &stranger,
            to.clone(),
            probe,
            context,
            PagedClaim::Chain(context)
        )
        .await,
        "/2 refuses a claim whose AUTHORIZE endpoint is not its TLS peer"
    );
    assert_eq!(
        accounts.frontiers(),
        before,
        "a foreign AUTHORIZE has no effect"
    );

    // An operation of the claim without a valid root signature.
    let from = accounts.claimant_server.endpoint();
    let own = accounts.claimant_endpoint_id();
    let tampered = unsigned_context(context);
    let probe = probe_with(context, own, good_capability);
    let claim = |local: IrohEndpointId, nonce: [u8; 32]| {
        tampered
            .claim(RecoveryClaimKind::Request, local, nonce)
            .unwrap()
    };
    assert!(
        !legacy_exchange(from, to.clone(), probe.clone(), claim).await,
        "/1 refuses a claim without a valid root signature"
    );
    assert!(
        !paged_exchange(
            &accounts.claimant,
            from,
            to.clone(),
            probe,
            context,
            PagedClaim::Chain(&tampered)
        )
        .await,
        "/2 refuses a claim without a valid root signature"
    );
    assert_eq!(
        accounts.frontiers(),
        before,
        "a non-root claim has no effect"
    );

    // The honest claim, as a control: the same exchange then succeeds.
    let probe = probe_with(context, own, good_capability);
    assert!(
        paged_exchange(
            &accounts.claimant,
            from,
            to,
            probe,
            context,
            PagedClaim::Chain(context)
        )
        .await,
        "the honest claimant's exchange ends cleanly"
    );
    assert_ne!(accounts.frontiers()[0], before[0], "the honest claim joins");
    stranger.close().await;
    accounts.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paged_recovery_claim_header_over_the_cap_is_refused_without_effect() {
    let accounts = Accounts::new().await;
    let before = accounts.frontiers();
    let context = &accounts.claimant_context;
    let probe = probe_with(
        context,
        accounts.claimant_endpoint_id(),
        context.material.capability(),
    );
    assert!(
        !paged_exchange(
            &accounts.claimant,
            accounts.claimant_server.endpoint(),
            accounts.responder_server.endpoint_addr(),
            probe,
            context,
            PagedClaim::OverCap(context),
        )
        .await,
        "/2 refuses a claim header over the paging cap"
    );
    assert_eq!(
        accounts.frontiers(),
        before,
        "an over-cap header has no effect"
    );
    accounts.shutdown().await;
}
