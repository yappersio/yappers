//! A newer discovery version may retain its key only while expanding access sources.
use super::*;
use hub_core::mailbox::provisioning::{RootSlotRoster, RosterSlot};
use hub_crypto::mailbox::{MailboxSigningKey, slot_id};

fn one_source(f: &Fixture) -> MailboxSyncState {
    let mut state = fixtures::image(f, 1, 1, 1);
    let mut locator = state.own_authority.decode().unwrap();
    locator.routes = BoundedVec::new(vec![locator.routes.as_slice()[0].clone()]).unwrap();
    let mut bootstrap = state.root_bootstrap.decode().unwrap();
    bootstrap.entries = BoundedVec::new(vec![bootstrap.entries.as_slice()[0].clone()]).unwrap();
    bootstrap.authority_access_hash = components::access_hash(&locator).unwrap();
    state.own_authority = CanonicalBytes::from_value(&locator).unwrap();
    state.root_bootstrap = CanonicalBytes::from_value(
        &f.local
            .root
            .sign_mailbox_request_bootstrap(bootstrap)
            .unwrap(),
    )
    .unwrap();
    state.rosters = BoundedVec::new(vec![state.rosters.as_slice()[0].clone()]).unwrap();
    state
}

fn sign_roster(f: &Fixture, mut roster: RootSlotRoster) -> CanonicalBytes<RootSlotRoster, 11368> {
    roster.revision += 1;
    CanonicalBytes::from_value(
        &f.local
            .mnemonic
            .derive_mailbox_root(roster.store_id)
            .unwrap()
            .recovery_signing()
            .sign_root_slot_roster(fixtures::service().public_key(), roster)
            .unwrap(),
    )
    .unwrap()
}

#[test]
fn additive_version_preserves_key_but_cannot_remove_a_device_slot() {
    for remove_slot in [false, true] {
        let f = Fixture::new();
        let mut before = one_source(&f);
        let mut roster = before.rosters.as_slice()[0].decode().unwrap();
        let extra = MailboxSigningKey::from_seed([199; 32].into());
        let mut slots = roster.slots.clone().into_inner();
        slots.push(
            CanonicalBytes::from_value(&RosterSlot {
                slot: slot_id(extra.public_key(), roster.store_id).unwrap(),
                slot_key: extra.public_key().into_bytes(),
                pending: false,
                activation_rule: None,
                ext: Default::default(),
            })
            .unwrap(),
        );
        slots.sort_by_key(|slot| slot.decode().unwrap().slot);
        roster.slots = BoundedVec::new(slots).unwrap();
        before.rosters = BoundedVec::new(vec![sign_roster(&f, roster)]).unwrap();
        fixtures::install(&f, before.clone());
        let mut after = fixtures::image(&f, 1, 1, 2);
        after.authority_epoch = 2;
        after.ext.key_epoch = Some(1);
        sign_version(&f, &mut after);
        let mut rosters = after.rosters.clone().into_inner();
        if remove_slot {
            let mut removed = rosters[0].decode().unwrap();
            removed.revision = before.rosters.as_slice()[0].decode().unwrap().revision;
            rosters[0] = sign_roster(&f, removed);
        } else {
            rosters[0] = before.rosters.as_slice()[0].clone();
        }
        after.rosters = BoundedVec::new(rosters).unwrap();
        let prepared = f
            .store
            .mailbox()
            .prepare_control_image(f.local.account(), after, |_| {
                Some(fixtures::service().public_key())
            })
            .unwrap();
        let result = f.store.mailbox().install_control_image(prepared);
        assert_eq!(result.is_ok(), !remove_slot);
        let current = f
            .store
            .mailbox()
            .current_control_image(f.local.account())
            .unwrap()
            .unwrap();
        assert_eq!(
            current.row().authority_epoch,
            if remove_slot { 1 } else { 2 }
        );
        assert_eq!(
            current.row().ext.key_epoch(current.row().authority_epoch),
            1
        );
        fixtures::install(&f, before);
        assert_eq!(
            f.store
                .mailbox()
                .current_control_image(f.local.account())
                .unwrap()
                .unwrap()
                .row()
                .authority_epoch,
            if remove_slot { 1 } else { 2 }
        );
    }
}

#[test]
fn unchanged_access_cannot_claim_a_new_content_version_without_rotation() {
    let f = Fixture::new();
    let mut state = fixtures::image(&f, 1, 1, 1);
    fixtures::install(&f, state.clone());
    state.authority_epoch = 2;
    state.ext.key_epoch = Some(1);
    sign_version(&f, &mut state);
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), state, |_| {
            Some(fixtures::service().public_key())
        })
        .unwrap();
    assert!(matches!(
        f.store.mailbox().install_control_image(prepared),
        Err(MailboxError::Conflict)
    ));
}

#[test]
fn newer_content_version_cannot_resurrect_an_old_access_key() {
    let f = Fixture::new();
    fixtures::install(&f, fixtures::image(&f, 1, 2, 2));
    let mut replay = fixtures::image(&f, 1, 1, 1);
    replay.authority_epoch = 3;
    replay.ext.key_epoch = Some(1);
    sign_version(&f, &mut replay);
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), replay, |_| {
            Some(fixtures::service().public_key())
        })
        .unwrap();
    assert!(matches!(
        f.store.mailbox().install_control_image(prepared),
        Err(MailboxError::Conflict)
    ));
    assert_eq!(
        f.store
            .mailbox()
            .current_control_image(f.local.account())
            .unwrap()
            .unwrap()
            .row()
            .authority_epoch,
        2
    );
}

fn sign_version(f: &Fixture, state: &mut MailboxSyncState) {
    let mut bootstrap = state.root_bootstrap.decode().unwrap();
    bootstrap.ext.authority_epoch = Some(state.authority_epoch);
    state.root_bootstrap = CanonicalBytes::from_value(
        &f.local
            .root
            .sign_mailbox_request_bootstrap(bootstrap)
            .unwrap(),
    )
    .unwrap();
}

#[test]
fn content_version_cannot_be_inflated_without_root_approval() {
    for forge_binding in [false, true] {
        let f = Fixture::new();
        let mut state = fixtures::image(&f, 1, 1, 1);
        state.authority_epoch = u32::MAX;
        state.ext.key_epoch = Some(1);
        if forge_binding {
            let mut bootstrap = state.root_bootstrap.decode().unwrap();
            bootstrap.ext.authority_epoch = Some(u32::MAX);
            state.root_bootstrap = CanonicalBytes::from_value(&bootstrap).unwrap();
        }
        assert!(
            f.store
                .mailbox()
                .prepare_control_image(f.local.account(), state, |_| Some(
                    fixtures::service().public_key()
                ))
                .is_err()
        );
    }
}

/// Claim 6: a newer access version may drop a slot only when it is bound to a device whose
/// revocation the account's installed authority holds, so a sibling's image that pruned a
/// revoked device's slot still converges here instead of failing as a removed device slot.
#[test]
fn additive_version_may_drop_a_revoked_devices_bound_slot() {
    let f = Fixture::new();
    let account = f.local.account();
    let mut before = one_source(&f);
    let mut roster = before.rosters.as_slice()[0].decode().unwrap();
    let extra = MailboxSigningKey::from_seed([198; 32].into());
    let mut slots = roster.slots.clone().into_inner();
    slots.push(
        CanonicalBytes::from_value(
            &RosterSlot {
                slot: slot_id(extra.public_key(), roster.store_id).unwrap(),
                slot_key: extra.public_key().into_bytes(),
                pending: false,
                activation_rule: None,
                ext: Default::default(),
            }
            .bound_to(f.sibling.device_id(), f.sibling.generation()),
        )
        .unwrap(),
    );
    slots.sort_by_key(|slot| slot.decode().unwrap().slot);
    roster.slots = BoundedVec::new(slots).unwrap();
    before.rosters = BoundedVec::new(vec![sign_roster(&f, roster)]).unwrap();
    fixtures::install(&f, before.clone());
    let mut after = fixtures::image(&f, 1, 1, 2);
    after.authority_epoch = 2;
    after.ext.key_epoch = Some(1);
    sign_version(&f, &mut after);
    let mut rosters = after.rosters.clone().into_inner();
    let mut pruned = rosters[0].decode().unwrap();
    pruned.revision = before.rosters.as_slice()[0].decode().unwrap().revision;
    rosters[0] = sign_roster(&f, pruned);
    after.rosters = BoundedVec::new(rosters).unwrap();
    // The sibling that pruned the slot already holds the revocation; this device does not yet.
    // Its install is deferred, never refused, and the staged sync digest stays retryable.
    let pages = sync_pages(&after);
    let digest = pages[0].digest;
    assert_eq!(offer(&f, &pages), Some(digest));
    let early = f
        .store
        .mailbox()
        .prepare_control_image(account, after.clone(), |_| {
            Some(fixtures::service().public_key())
        })
        .unwrap();
    assert!(matches!(
        f.store.mailbox().install_control_image(early),
        Err(MailboxError::PendingAuthority)
    ));
    // Every sibling session start re-installs the retained complete transfer
    // (`retained_sync_state`); a refused digest would be gone from it for good.
    let retained = |f: &Fixture| {
        f.store
            .mailbox()
            .retained_sync_state(account, f.sibling.device_id())
            .unwrap()
            .map(|(page, _)| page.digest)
    };
    assert_eq!(
        retained(&f),
        Some(digest),
        "a deferred image stays retained for the next session"
    );
    let mut operations = f.local.authority.operations().to_vec();
    let height = operations
        .iter()
        .map(|op| op.unsigned.id_body.logical_height)
        .max()
        .unwrap()
        + 1;
    operations.push(
        f.local
            .root
            .revoke_device_with_lanes(
                f.sibling.device_id(),
                f.sibling.generation(),
                0,
                None,
                hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
                None,
                hub_core::governance::GovernanceRefs::new(
                    f.local.authority.governance_heads().to_vec(),
                )
                .unwrap(),
                height,
                1,
            )
            .unwrap(),
    );
    let current = hub_viewbase::ValidatedMailboxAuthority::validate(account, operations).unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_authority(account, current)
        .unwrap();
    f.store
        .mailbox()
        .install_control_authority(prepared)
        .unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(account, after, |_| Some(fixtures::service().public_key()))
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    assert_eq!(
        f.store
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .unwrap()
            .row()
            .authority_epoch,
        2
    );
}

/// `state` as the sync pages a sibling offers.
fn sync_pages(state: &MailboxSyncState) -> Vec<hub_core::mailbox::sync_types::MailboxStatePage> {
    let bytes = encode_canonical_body(state).unwrap();
    let digest = *blake3::hash(&bytes).as_bytes();
    let count = u32::try_from(bytes.len().div_ceil(1000)).unwrap();
    bytes
        .chunks(1000)
        .enumerate()
        .map(
            |(index, payload)| hub_core::mailbox::sync_types::MailboxStatePage {
                state_id: digest,
                publisher_revision: state.publisher_revision,
                index: u32::try_from(index).unwrap(),
                count,
                total_bytes: u32::try_from(bytes.len()).unwrap(),
                digest,
                payload: hub_core::bounded::BoundedBytes::new(payload.to_vec()).unwrap(),
                ext: Default::default(),
            },
        )
        .collect()
}

/// Offers every page of a transfer; the complete state's digest once all are staged.
fn offer(
    f: &Fixture,
    pages: &[hub_core::mailbox::sync_types::MailboxStatePage],
) -> Option<[u8; 32]> {
    let mut complete = None;
    for page in pages {
        complete = f
            .store
            .mailbox()
            .stage_sync_page(f.local.account(), f.sibling.device_id(), page)
            .unwrap()
            .map(|bytes| *blake3::hash(&bytes).as_bytes())
            .or(complete);
    }
    complete
}
