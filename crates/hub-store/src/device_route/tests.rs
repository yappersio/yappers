//! Never-brick A6/ST-01 (2026-11-29): route rows follow live devices and live relationships,
//! never the device or friend history.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use hub_core::{
    governance::GovernanceRefs,
    ids::{AccountId, DeviceId, IrohEndpointId},
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned,
        DirectRouteAddress, RelayUrls,
    },
    wire::WireVersion,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use hub_viewbase::validate_complete_governance;
use redb::{ReadableDatabase, ReadableTable};

use super::{DeviceRouteInstallOutcome, MAX_DEVICE_ROUTES_PER_ACCOUNT, selector_key};
use crate::{Store, schema};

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

fn route(account_id: AccountId, device: &DeviceKeyBundle) -> DeviceRouteEnvelope {
    device
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            route_generation: 1,
            issued_at_ms: 100,
            expires_at_ms: 10_000,
            hint_mode: DeviceRouteHintMode::DIRECT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(vec![DirectRouteAddress::Ipv4 {
                octets: [127, 0, 0, 1],
                port: 4_000,
            }])
            .unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}

fn account_rows(store: &Store, account: AccountId) -> usize {
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::DEVICE_ROUTES).unwrap();
    table
        .iter()
        .unwrap()
        .filter(|row| {
            row.as_ref()
                .unwrap()
                .0
                .value()
                .starts_with(account.as_bytes())
        })
        .count()
}

/// Copies `template`'s row under `count` selectors of devices the account no longer lists:
/// the rows twice the old per-account bound of device history would have left.
fn fill_history(store: &Store, account: AccountId, template: &[u8], count: usize) {
    let write = store.database().begin_write().unwrap();
    {
        let mut table = write.open_table(schema::DEVICE_ROUTES).unwrap();
        let value = table.get(template).unwrap().unwrap().value().to_vec();
        for index in 0..count {
            let mut device = [0xd0_u8; 32];
            device[..4].copy_from_slice(&u32::try_from(index).unwrap().to_be_bytes());
            let key = selector_key(super::DeviceRouteSelector {
                account_id: account,
                device_id: DeviceId::from_bytes(device),
                device_generation: 1,
            });
            table.insert(key.as_slice(), value.as_slice()).unwrap();
        }
    }
    write.commit().unwrap();
}

#[test]
fn removed_devices_routes_never_block_a_new_device() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let account = root.account_id();
    let first = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
    let first_auth = root
        .authorize_device(
            &first,
            IrohEndpointId::from_bytes([41; 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    store.governance().append(&first_auth, &[]).unwrap();
    let authority = validate_complete_governance(account, std::slice::from_ref(&first_auth))
        .unwrap()
        .authority_snapshot()
        .unwrap();
    store
        .device_routes()
        .admit(&authority, &route(account, &first), 200)
        .unwrap();
    let first_key = selector_key(super::DeviceRouteSelector {
        account_id: account,
        device_id: first.device_id(),
        device_generation: first.generation(),
    });
    fill_history(
        &store,
        account,
        &first_key,
        2 * MAX_DEVICE_ROUTES_PER_ACCOUNT,
    );

    let second = DeviceKeyBundle::generate(1, &mut PatternEntropy(60)).unwrap();
    let second_auth = root
        .authorize_device(
            &second,
            IrohEndpointId::from_bytes([42; 32]),
            GovernanceRefs::new(vec![first_auth.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    store
        .governance()
        .append(&second_auth, &[first_auth.unsigned.governance_op_id])
        .unwrap();
    let authority =
        validate_complete_governance(account, &[first_auth.clone(), second_auth.clone()])
            .unwrap()
            .authority_snapshot()
            .unwrap();
    assert_eq!(
        store
            .device_routes()
            .admit(&authority, &route(account, &second), 300)
            .unwrap(),
        DeviceRouteInstallOutcome::Inserted
    );
    // Only the two active devices keep rows.
    assert_eq!(account_rows(&store, account), 2);
}

#[test]
fn a_retired_peers_routes_go_unless_another_local_account_holds_it() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let peer = root.account_id();
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
    let auth = root
        .authorize_device(
            &device,
            IrohEndpointId::from_bytes([41; 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    store.governance().append(&auth, &[]).unwrap();
    let authority = validate_complete_governance(peer, std::slice::from_ref(&auth))
        .unwrap()
        .authority_snapshot()
        .unwrap();
    store
        .device_routes()
        .admit(&authority, &route(peer, &device), 200)
        .unwrap();
    let local = AccountId::from_bytes([7; 32]);
    let usage = |accounts: &[AccountId]| {
        let write = store.database().begin_write().unwrap();
        {
            let mut table = write.open_table(schema::RELATIONSHIP_USAGE).unwrap();
            for account in accounts {
                table
                    .insert(account.as_bytes().as_slice(), [0_u8].as_slice())
                    .unwrap();
            }
        }
        write.commit().unwrap();
    };
    // The peer is itself an account of this store: its rows are its own siblings' routes.
    usage(&[local, peer]);
    let write = store.database().begin_write().unwrap();
    super::remove_retired_peer_routes_in_write(&write, local, peer).unwrap();
    write.commit().unwrap();
    assert_eq!(account_rows(&store, peer), 1);

    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::RELATIONSHIP_USAGE)
        .unwrap()
        .remove(peer.as_bytes().as_slice())
        .unwrap();
    super::remove_retired_peer_routes_in_write(&write, local, peer).unwrap();
    write.commit().unwrap();
    assert_eq!(account_rows(&store, peer), 0);
}

/// Review 2026-11-30 (A6): the prepared admission paths (manifest adoption, accepted contacts,
/// HubCards) are not refused by device history either, and drop it when they write; a stale
/// authority never prunes, because admission refuses it first.
#[test]
fn prepared_admission_ignores_and_drops_device_history_and_stale_authority_never_prunes() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let account = root.account_id();
    let first = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
    let first_auth = root
        .authorize_device(
            &first,
            IrohEndpointId::from_bytes([41; 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    store.governance().append(&first_auth, &[]).unwrap();
    let stale = validate_complete_governance(account, std::slice::from_ref(&first_auth))
        .unwrap()
        .authority_snapshot()
        .unwrap();
    store
        .device_routes()
        .admit(&stale, &route(account, &first), 200)
        .unwrap();
    let first_key = selector_key(super::DeviceRouteSelector {
        account_id: account,
        device_id: first.device_id(),
        device_generation: first.generation(),
    });
    fill_history(
        &store,
        account,
        &first_key,
        2 * MAX_DEVICE_ROUTES_PER_ACCOUNT,
    );
    let second = DeviceKeyBundle::generate(1, &mut PatternEntropy(60)).unwrap();
    let second_auth = root
        .authorize_device(
            &second,
            IrohEndpointId::from_bytes([42; 32]),
            GovernanceRefs::new(vec![first_auth.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    store
        .governance()
        .append(&second_auth, &[first_auth.unsigned.governance_op_id])
        .unwrap();
    let current = validate_complete_governance(account, &[first_auth, second_auth])
        .unwrap()
        .authority_snapshot()
        .unwrap();
    // A stale authority is refused before it could prune anything.
    assert!(matches!(
        store
            .device_routes()
            .admit(&stale, &route(account, &second), 300),
        Err(super::DeviceRouteStoreError::DeviceNotActive)
            | Err(super::DeviceRouteStoreError::GovernanceChanged)
    ));
    assert_eq!(
        account_rows(&store, account),
        2 * MAX_DEVICE_ROUTES_PER_ACCOUNT + 1
    );
    let read = store.database().begin_read().unwrap();
    let prepared = super::prepared::prepare_route_admission_in_read(
        &read,
        &current,
        &route(account, &second),
        300,
    )
    .unwrap();
    drop(read);
    let write = store.database().begin_write().unwrap();
    let checked =
        super::prepared::check_route_admission_in_write(&write, &current, &prepared).unwrap();
    super::prepared::apply_checked_route_admission_in_write(checked).unwrap();
    write.commit().unwrap();
    assert_eq!(account_rows(&store, account), 2);
}
