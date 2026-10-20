use hub_core::{
    governance::GovernanceRefs,
    ids::{AccountId, IrohEndpointId, MailboxInboxId},
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned,
        DirectRouteAddress, RelayUrls,
    },
    wire::{Ed25519Signature, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_store::{
    DeviceRouteInstallOutcome, DeviceRouteSelector, DeviceRouteStoreError,
    MAX_DEVICE_ROUTE_BYTES_PER_ACCOUNT, MAX_DEVICE_ROUTE_BYTES_TOTAL,
    MAX_DEVICE_ROUTES_PER_ACCOUNT, MAX_DEVICE_ROUTES_TOTAL, Store,
};
use hub_viewbase::{GovernanceAuthoritySnapshot, validate_complete_governance};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct Fixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    account_id: AccountId,
    endpoint_id: IrohEndpointId,
    authority: GovernanceAuthoritySnapshot,
    authorization: hub_core::governance::GovernanceEnvelope,
}

impl Fixture {
    fn new(marker: u8) -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let account_id = root.account_id();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
        let endpoint_id = IrohEndpointId::from_bytes([marker.wrapping_add(40); 32]);
        let authorization = root
            .authorize_device(
                &device,
                endpoint_id,
                MailboxInboxId::from_bytes([marker.wrapping_add(80); 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let authority =
            validate_complete_governance(account_id, std::slice::from_ref(&authorization))
                .unwrap()
                .authority_snapshot()
                .unwrap();
        Self {
            root,
            device,
            account_id,
            endpoint_id,
            authority,
            authorization,
        }
    }

    fn install_authority(&self, store: &Store) {
        store.governance().append(&self.authorization, &[]).unwrap();
    }

    fn selector(&self) -> DeviceRouteSelector {
        DeviceRouteSelector {
            account_id: self.account_id,
            device_id: self.device.device_id(),
            device_generation: self.device.generation(),
        }
    }

    fn route(
        &self,
        route_generation: u64,
        issued_at_ms: u64,
        expires_at_ms: u64,
        port: u16,
    ) -> DeviceRouteEnvelope {
        self.device
            .sign_device_route(DeviceRouteUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.account_id,
                device_id: self.device.device_id(),
                device_generation: self.device.generation(),
                route_generation,
                issued_at_ms,
                expires_at_ms,
                hint_mode: DeviceRouteHintMode::DIRECT_ONLY,
                direct_addresses: DeviceRouteDirectAddresses::new(vec![DirectRouteAddress::Ipv4 {
                    octets: [127, 0, 0, 1],
                    port,
                }])
                .unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap()
    }
}

#[test]
fn admission_binds_signature_selector_and_stable_endpoint() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(10);
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.install_authority(&store);
    let repository = store.device_routes();
    let selector = fixture.selector();
    let route = fixture.route(1, 100, 10_000, 4_001);

    let mut bad_signature = route.clone();
    bad_signature.device_signature = Ed25519Signature::from_bytes([0x55; 64]);
    assert!(matches!(
        repository.admit(&fixture.authority, &bad_signature, 200),
        Err(DeviceRouteStoreError::Crypto(_))
    ));
    assert_eq!(repository.state(selector).unwrap(), None);

    assert_eq!(
        repository.admit(&fixture.authority, &route, 200).unwrap(),
        DeviceRouteInstallOutcome::Inserted
    );
    let selected = repository
        .selected_for_dial(&fixture.authority, selector, 250)
        .unwrap();
    assert_eq!(selected.endpoint_id(), fixture.endpoint_id);
    assert_eq!(selected.route(), &route);
    assert_eq!(
        selected.route().unsigned.direct_addresses.as_slice(),
        &[DirectRouteAddress::Ipv4 {
            octets: [127, 0, 0, 1],
            port: 4_001,
        }]
    );

    assert!(matches!(
        repository.selected_with_token(
            &fixture.authority,
            selector,
            IrohEndpointId::from_bytes([99; 32]),
            250,
        ),
        Err(DeviceRouteStoreError::AuthenticatedEndpointMismatch)
    ));
    let before = repository.state(selector).unwrap();
    let mut wrong_account = fixture.route(2, 100, 10_000, 4_002);
    wrong_account.unsigned.account_id = AccountId::from_bytes([99; 32]);
    assert!(matches!(
        repository.admit(&fixture.authority, &wrong_account, 300),
        Err(DeviceRouteStoreError::AuthoritySelectorMismatch)
    ));
    assert_eq!(repository.state(selector).unwrap(), before);
}

#[test]
fn lower_equal_conflict_and_higher_recovery_are_durable() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(20);
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.install_authority(&store);
    let repository = store.device_routes();
    let selector = fixture.selector();
    let generation_two = fixture.route(2, 100, 10_000, 4_002);
    assert_eq!(
        repository
            .admit(&fixture.authority, &generation_two, 200)
            .unwrap(),
        DeviceRouteInstallOutcome::Inserted
    );

    let before_lower = repository.state(selector).unwrap();
    assert!(matches!(
        repository.admit(
            &fixture.authority,
            &fixture.route(1, 100, 10_000, 4_001),
            9_000
        ),
        Err(DeviceRouteStoreError::RouteGenerationRollback {
            installed: 2,
            proposed: 1,
        })
    ));
    assert_eq!(repository.state(selector).unwrap(), before_lower);
    assert_eq!(
        repository
            .admit(&fixture.authority, &generation_two, 250)
            .unwrap(),
        DeviceRouteInstallOutcome::AlreadyCurrent
    );

    let conflicting = fixture.route(2, 100, 10_000, 4_099);
    assert_eq!(
        repository
            .admit(&fixture.authority, &conflicting, 300)
            .unwrap(),
        DeviceRouteInstallOutcome::Conflicted
    );
    let conflict_state = repository.state(selector).unwrap().unwrap();
    assert_eq!(conflict_state.maximum_generation(), 2);
    assert_eq!(conflict_state.conflict_digests().len(), 2);
    assert!(conflict_state.selected_envelope().is_none());
    assert!(matches!(
        repository.selected_for_dial(&fixture.authority, selector, 350),
        Err(DeviceRouteStoreError::RouteGenerationConflicted { generation: 2 })
    ));

    let before_third = repository.state(selector).unwrap();
    assert!(matches!(
        repository.admit(
            &fixture.authority,
            &fixture.route(2, 100, 10_000, 4_100),
            9_500
        ),
        Err(DeviceRouteStoreError::RouteGenerationConflicted { generation: 2 })
    ));
    assert_eq!(repository.state(selector).unwrap(), before_third);

    let generation_three = fixture.route(3, 100, 10_000, 4_003);
    assert_eq!(
        repository
            .admit(&fixture.authority, &generation_three, 400)
            .unwrap(),
        DeviceRouteInstallOutcome::Updated
    );
    let recovered = repository.state(selector).unwrap().unwrap();
    assert_eq!(recovered.maximum_generation(), 3);
    assert!(recovered.conflict_digests().is_empty());
    assert_eq!(recovered.selected_envelope(), Some(&generation_three));
}

#[test]
fn expiry_tombstone_survives_restart_and_clock_rollback() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(30);
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.install_authority(&store);
    let selector = fixture.selector();
    let route = fixture.route(1, 100, 500, 4_001);
    assert_eq!(
        store
            .device_routes()
            .admit(&fixture.authority, &route, 200)
            .unwrap(),
        DeviceRouteInstallOutcome::Inserted
    );
    assert!(matches!(
        store.device_routes().selected_with_token(
            &fixture.authority,
            selector,
            fixture.endpoint_id,
            500,
        ),
        Err(DeviceRouteStoreError::RouteExpired { generation: 1 })
    ));
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    let state = reopened.device_routes().state(selector).unwrap().unwrap();
    assert!(state.expired());
    assert_eq!(state.maximum_generation(), 1);
    assert_eq!(state.generation_observed_time_high_water_ms(), 500);
    assert!(state.selected_envelope().is_none());
    assert_eq!(
        reopened
            .device_routes()
            .admit(&fixture.authority, &route, 300)
            .unwrap(),
        DeviceRouteInstallOutcome::AlreadyCurrent
    );
    assert!(
        reopened
            .device_routes()
            .state(selector)
            .unwrap()
            .unwrap()
            .expired()
    );

    let higher = fixture.route(2, 100, 1_000, 4_002);
    assert_eq!(
        reopened
            .device_routes()
            .admit(&fixture.authority, &higher, 300)
            .unwrap(),
        DeviceRouteInstallOutcome::Updated
    );
    assert_eq!(
        reopened
            .device_routes()
            .state(selector)
            .unwrap()
            .unwrap()
            .generation_observed_time_high_water_ms(),
        300
    );
}

#[test]
fn route_token_detects_table_change_and_persists_expiry() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(40);
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.install_authority(&store);
    let repository = store.device_routes();
    let selector = fixture.selector();
    let first = fixture.route(1, 100, 900, 4_001);
    repository.admit(&fixture.authority, &first, 200).unwrap();
    let (_, stale_token) = repository
        .selected_with_token(&fixture.authority, selector, fixture.endpoint_id, 250)
        .unwrap();
    let before_wrong_endpoint = repository.state(selector).unwrap();
    assert!(matches!(
        repository.recheck_token(
            &fixture.authority,
            &stale_token,
            IrohEndpointId::from_bytes([99; 32]),
            300,
        ),
        Err(DeviceRouteStoreError::AuthenticatedEndpointMismatch)
    ));
    assert_eq!(repository.state(selector).unwrap(), before_wrong_endpoint);

    let second = fixture.route(2, 100, 900, 4_002);
    repository.admit(&fixture.authority, &second, 300).unwrap();
    assert!(matches!(
        repository.recheck_token(&fixture.authority, &stale_token, fixture.endpoint_id, 350,),
        Err(DeviceRouteStoreError::RouteChanged)
    ));
    let (_, current_token) = repository
        .selected_with_token(&fixture.authority, selector, fixture.endpoint_id, 400)
        .unwrap();
    assert!(matches!(
        repository.recheck_token(&fixture.authority, &current_token, fixture.endpoint_id, 900,),
        Err(DeviceRouteStoreError::RouteExpired { generation: 2 })
    ));
    assert!(repository.state(selector).unwrap().unwrap().expired());
}

#[test]
fn route_token_reports_a_new_conflict_for_its_exact_principal() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(41);
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.install_authority(&store);
    let repository = store.device_routes();
    let selector = fixture.selector();
    let selected = fixture.route(1, 100, 900, 4_001);
    repository
        .admit(&fixture.authority, &selected, 200)
        .unwrap();
    let (_, token) = repository
        .selected_with_token(&fixture.authority, selector, fixture.endpoint_id, 250)
        .unwrap();
    let conflicting = fixture.route(1, 101, 900, 4_099);
    assert_eq!(
        repository
            .admit(&fixture.authority, &conflicting, 300)
            .unwrap(),
        DeviceRouteInstallOutcome::Conflicted
    );

    assert!(matches!(
        repository.recheck_token(&fixture.authority, &token, fixture.endpoint_id, 350),
        Err(DeviceRouteStoreError::RouteGenerationConflicted { generation: 1 })
    ));
}

/// A token proves its own row only: another principal's route commit, even a conflict, leaves
/// it valid (review store #3).
#[test]
fn route_token_survives_an_unrelated_principal_conflict() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(42);
    let other = DeviceKeyBundle::generate(1, &mut PatternEntropy(43)).unwrap();
    let other_endpoint = IrohEndpointId::from_bytes([84; 32]);
    let other_authorization = fixture
        .root
        .authorize_device(
            &other,
            other_endpoint,
            fixture.authority.manifest().id_body.mailbox_inbox_id,
            GovernanceRefs::new(vec![fixture.authorization.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    let operations = [fixture.authorization.clone(), other_authorization.clone()];
    let authority = validate_complete_governance(fixture.account_id, &operations)
        .unwrap()
        .authority_snapshot()
        .unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.install_authority(&store);
    store
        .governance()
        .append(
            &other_authorization,
            &[fixture.authorization.unsigned.governance_op_id],
        )
        .unwrap();
    let repository = store.device_routes();
    let selected = fixture.route(1, 100, 900, 4_001);
    repository.admit(&authority, &selected, 200).unwrap();
    let (_, token) = repository
        .selected_with_token(&authority, fixture.selector(), fixture.endpoint_id, 250)
        .unwrap();
    let other_route = other
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: fixture.account_id,
            device_id: other.device_id(),
            device_generation: other.generation(),
            route_generation: 1,
            issued_at_ms: 100,
            expires_at_ms: 900,
            hint_mode: DeviceRouteHintMode::DIRECT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(vec![DirectRouteAddress::Ipv4 {
                octets: [127, 0, 0, 1],
                port: 4_002,
            }])
            .unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    repository.admit(&authority, &other_route, 300).unwrap();
    let mut conflicting = other_route.clone();
    conflicting.unsigned.direct_addresses =
        DeviceRouteDirectAddresses::new(vec![DirectRouteAddress::Ipv4 {
            octets: [127, 0, 0, 1],
            port: 4_099,
        }])
        .unwrap();
    conflicting = other
        .sign_device_route(conflicting.unsigned)
        .expect("sign unrelated conflicting route");
    assert_eq!(
        repository.admit(&authority, &conflicting, 350).unwrap(),
        DeviceRouteInstallOutcome::Conflicted
    );

    assert_eq!(
        repository
            .recheck_token(&authority, &token, fixture.endpoint_id, 400)
            .unwrap(),
        selected
    );
}

#[test]
fn rejected_candidates_and_stale_authority_have_zero_route_effect() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(50);
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.install_authority(&store);
    let repository = store.device_routes();
    let selector = fixture.selector();
    repository
        .admit(
            &fixture.authority,
            &fixture.route(5, 100, 10_000, 4_005),
            200,
        )
        .unwrap();

    let before_future = repository.state(selector).unwrap();
    assert!(matches!(
        repository.admit(
            &fixture.authority,
            &fixture.route(6, 400_001, 500_000, 4_006),
            1,
        ),
        Err(DeviceRouteStoreError::IssuedTooFarInFuture { .. })
    ));
    assert_eq!(repository.state(selector).unwrap(), before_future);

    let mut invalid_shape = fixture.route(6, 100, 10_000, 4_006);
    invalid_shape.unsigned.direct_addresses = DeviceRouteDirectAddresses::new(Vec::new()).unwrap();
    let before_shape = repository.state(selector).unwrap();
    assert!(matches!(
        repository.admit(&fixture.authority, &invalid_shape, 300),
        Err(DeviceRouteStoreError::InvalidRoute)
    ));
    assert_eq!(repository.state(selector).unwrap(), before_shape);

    let other = DeviceKeyBundle::generate(1, &mut PatternEntropy(70)).unwrap();
    let next = fixture
        .root
        .authorize_device(
            &other,
            IrohEndpointId::from_bytes([71; 32]),
            fixture.authority.manifest().id_body.mailbox_inbox_id,
            GovernanceRefs::new(vec![fixture.authorization.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    store
        .governance()
        .append(&next, &[fixture.authorization.unsigned.governance_op_id])
        .unwrap();
    let before_stale_authority = repository.state(selector).unwrap();
    assert!(matches!(
        repository.admit(
            &fixture.authority,
            &fixture.route(6, 100, 10_000, 4_006),
            300
        ),
        Err(DeviceRouteStoreError::GovernanceChanged)
    ));
    assert_eq!(repository.state(selector).unwrap(), before_stale_authority);
}

#[test]
fn quota_limits_are_ordered_and_startup_audit_accepts_durable_rows() {
    const _: () = assert!(MAX_DEVICE_ROUTES_PER_ACCOUNT > 0);
    const _: () = assert!(MAX_DEVICE_ROUTES_PER_ACCOUNT <= MAX_DEVICE_ROUTES_TOTAL);
    const _: () = assert!(MAX_DEVICE_ROUTE_BYTES_PER_ACCOUNT > 0);
    const _: () = assert!(MAX_DEVICE_ROUTE_BYTES_PER_ACCOUNT <= MAX_DEVICE_ROUTE_BYTES_TOTAL);

    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(60);
    let selector = fixture.selector();
    let store = Store::open(Some(temp.path())).unwrap();
    fixture.install_authority(&store);
    store
        .device_routes()
        .admit(
            &fixture.authority,
            &fixture.route(1, 100, 10_000, 4_001),
            200,
        )
        .unwrap();
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    let audited = reopened.device_routes().state(selector).unwrap().unwrap();
    assert_eq!(audited.maximum_generation(), 1);
    assert!(!audited.expired());
}
