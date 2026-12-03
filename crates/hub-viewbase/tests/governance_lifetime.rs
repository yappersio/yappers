//! Never-brick (L6): an account's own governance grows only with its own pairings, a few
//! hundred bytes each. Reduction cost must stay linear in that history.

use std::time::{Duration, Instant};

use hub_core::{
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{DeviceId, IrohEndpointId},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_viewbase::validate_complete_governance;

const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                        abandon abandon about";

struct CounterEntropy(u64);

impl EntropySource for CounterEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        for chunk in destination.chunks_mut(8) {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let bytes = self.0.to_le_bytes();
            chunk.copy_from_slice(&bytes[..chunk.len()]);
        }
        Ok(())
    }
}

/// The device id the key bundle draws first, then fresh key material.
struct FixedIdEntropy<'a> {
    id: Option<[u8; 32]>,
    rest: &'a mut CounterEntropy,
}

impl EntropySource for FixedIdEntropy<'_> {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        match self.id.take() {
            Some(id) if destination.len() == id.len() => {
                destination.copy_from_slice(&id);
                Ok(())
            }
            _ => self.rest.fill(destination),
        }
    }
}

/// A linear governance history: one device that stays, then `cycles` pair/remove cycles of a
/// second device, each a fresh generation with fresh keys.
pub fn pairing_history(root: &RootSigningKey, cycles: u32) -> Vec<GovernanceEnvelope> {
    let mut entropy = CounterEntropy(7);
    let mut operations = Vec::with_capacity(1 + 2 * cycles as usize);
    let stays = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    operations.push(
        root.authorize_device(
            &stays,
            IrohEndpointId::from_bytes([1; 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap(),
    );
    let cycled = DeviceId::from_bytes([2; 32]);
    for generation in 1..=cycles {
        let device = DeviceKeyBundle::generate(
            generation,
            &mut FixedIdEntropy {
                id: Some(cycled.into_bytes()),
                rest: &mut entropy,
            },
        )
        .unwrap();
        let parent = operations.last().unwrap();
        let height = parent.unsigned.id_body.logical_height + 1;
        let authorize = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes(*device.signing_key().public_key().as_bytes()),
                GovernanceRefs::new(vec![parent.unsigned.governance_op_id]).unwrap(),
                height,
            )
            .unwrap();
        let revoke = root
            .revoke_device(
                cycled,
                generation,
                0,
                None,
                GovernanceRefs::new(vec![authorize.unsigned.governance_op_id]).unwrap(),
                height + 1,
            )
            .unwrap();
        operations.push(authorize);
        operations.push(revoke);
    }
    operations
}

fn root() -> RootSigningKey {
    AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap()
}

fn reduce_time(root: &RootSigningKey, operations: &[GovernanceEnvelope]) -> Duration {
    let started = Instant::now();
    let complete = validate_complete_governance(root.account_id(), operations).unwrap();
    let elapsed = started.elapsed();
    assert_eq!(complete.reduction().accepted.len(), operations.len());
    elapsed
}

/// Cost at twice the history stays about twice: reducing 2N operations takes well under four
/// times reducing N (a quadratic reducer would take four).
#[test]
fn reducing_twice_the_history_costs_about_twice() {
    let root = root();
    let small = pairing_history(&root, 2_000);
    let large = pairing_history(&root, 4_000);
    // Warm up once so allocation and lazy init do not count against the small run.
    reduce_time(&root, &small);
    let small_time = (0..3).map(|_| reduce_time(&root, &small)).min().unwrap();
    let large_time = (0..3).map(|_| reduce_time(&root, &large)).min().unwrap();
    let ratio = large_time.as_secs_f64() / small_time.as_secs_f64();
    eprintln!(
        "governance reduce: {small_time:?} for 4k ops, {large_time:?} for 8k ops, ratio {ratio:.2}"
    );
    assert!(
        ratio < 3.0,
        "governance reduction is super-linear: ratio {ratio:.2}"
    );
}

/// Never-brick: an account rebuilds its view from its own persisted earlier manifests, each one
/// checked again under the current governance. That check summed every manifest's whole
/// ancestor closure against one 100,000-operation work budget, so a linear history of a few
/// hundred pairings (closures 1 + 2 + ... + n) exhausted it and the account's own view stopped
/// building. Its earlier manifests must keep checking out, however long its history.
#[test]
fn an_accounts_earlier_manifests_keep_checking_out_after_hundreds_of_pairings() {
    let root = root();
    let operations = pairing_history(&root, 300);
    let complete = validate_complete_governance(root.account_id(), &operations).unwrap();
    let current = complete.reduction().manifest.clone().unwrap();
    let historical = hub_viewbase::historical_manifests(&complete, &operations);
    assert!(
        historical.len() >= 200,
        "{} earlier manifests",
        historical.len()
    );
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .seed_from_complete_governance(&current, &operations, &complete)
        .unwrap();
    let anchor = catalog
        .trusted_manifest_anchor(current.manifest_id)
        .unwrap();
    catalog
        .validate_and_insert_from_trusted_anchor_batch(historical.iter(), &anchor)
        .unwrap();
    for manifest in &historical {
        assert!(catalog.manifest(manifest.manifest_id).is_some());
    }
}

/// Never-brick L6: an account past twice the old 100,000-operation governance cap (100,000
/// pair and remove cycles, 200,001 operations) still reduces, within the ancestry work budget,
/// and its devices still verify. Slow in debug builds (minutes), so it runs on request:
/// `cargo test -p hub-viewbase --test governance_lifetime -- --ignored`.
#[test]
#[ignore = "lifetime stress: about 200,000 signed operations"]
fn an_account_past_twice_the_old_governance_cap_still_reduces() {
    let root = root();
    let operations = pairing_history(&root, 100_000);
    assert_eq!(operations.len(), 200_001);
    let complete = validate_complete_governance(root.account_id(), &operations).unwrap();
    assert_eq!(complete.reduction().accepted.len(), operations.len());
    let manifest = complete.reduction().manifest.clone().unwrap();
    assert_eq!(manifest.id_body.generation, 200_001);
    assert_eq!(manifest.id_body.active_devices.as_slice().len(), 1);
}
