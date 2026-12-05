//! Unknown recovery rows survive alongside understood contacts and mailbox secrets.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::{
    codec::{CanonicalBody, CanonicalWireError, encode_canonical_body},
    mailbox::{
        authority::{AuthorityLocator, AuthorityRoute},
        ids::{GrantId, StoreId},
        request::RequestEntry,
        service::StoreIntroduction,
    },
};

fn future<T: CanonicalBody, const N: usize>(body: &T) -> CanonicalBytes<T, N> {
    let mut raw = postcard::to_allocvec(body).unwrap();
    raw.pop();
    CanonicalBytes::from_bytes_preserving_unknown(raw).unwrap()
}

fn metadata() -> RecoveryMetadata {
    let store_id = StoreId::from_bytes([1; 16]);
    let introduction = StoreIntroduction {
        store_id,
        endpoint: [2; 32],
        service_key: [3; 32],
        relay_hint: BoundedBytes::new(vec![]).unwrap(),
        expires_at: 9000,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let route = AuthorityRoute {
        store: CanonicalBytes::from_value(&introduction).unwrap(),
        record_id: [4; 32],
        read_grant: GrantId::from_bytes([5; 16]),
        read_seed: [6; 32],
        ext: Default::default(),
    };
    let authority = AuthorityLocator {
        manifest_id: [7; 32],
        revision: 1,
        plaintext_hash: [8; 32],
        seal_key: [9; 32],
        routes: BoundedVec::new(vec![CanonicalBytes::from_value(&route).unwrap()]).unwrap(),
        ext: Default::default(),
    };
    let bootstrap = RequestBootstrap {
        epoch: 1,
        request_key: [1; 32],
        copy_key: [2; 32],
        entries: BoundedVec::new(vec![
            CanonicalBytes::from_value(&RequestEntry {
                store_id,
                entry_id: [3; 16],
                ext: Default::default(),
            })
            .unwrap(),
        ])
        .unwrap(),
        invitation_token: [4; 32],
        authority_access_hash: [5; 32],
        root_signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let mailbox = MailboxSyncState {
        account: AccountId::from_bytes([1; 32]),
        publisher_revision: 1,
        mrs: [2; 32],
        epoch: 1,
        authority_epoch: 1,
        request_epoch: 1,
        retained: BoundedVec::new(vec![]).unwrap(),
        rosters: BoundedVec::new(vec![]).unwrap(),
        certificates: BoundedVec::new(vec![]).unwrap(),
        grants: BoundedVec::new(vec![]).unwrap(),
        received: BoundedVec::new(vec![]).unwrap(),
        own_authority: CanonicalBytes::from_value(&authority).unwrap(),
        root_bootstrap: CanonicalBytes::from_value(&bootstrap).unwrap(),
        ext: Default::default(),
    };
    RecoveryMetadata {
        mailbox: CanonicalBytes::from_value(&mailbox).unwrap(),
        manifest: BoundedBytes::new(vec![]).unwrap(),
        governance_heads: BoundedVec::new(vec![]).unwrap(),
        contacts: BoundedVec::new(vec![]).unwrap(),
        ext: Default::default(),
    }
}

/// The recovery metadata extension now keeps 4 KiB besides its Space directory, and the
/// larger region still fits both the record stream bound and the 48 MiB reference plan.
#[test]
fn recovery_metadata_extension_keeps_four_kib_beside_the_space_directory() {
    assert_eq!(RECOVERY_METADATA_EXT_BASE_BYTES, 4 * 1024);
    assert_eq!(
        RECOVERY_METADATA_EXT_BYTES,
        RECOVERY_METADATA_EXT_BASE_BYTES + RECOVERY_SPACES_EXT_BYTES
    );
    assert_eq!(RECOVERY_METADATA_BYTES, 79_990_047);
    assert_eq!(RECOVERY_START_BYTES, 79_990_485);

    let mut with_field = metadata();
    with_field.ext.unknown.push(8, vec![0x5A; 4_000]);
    let raw = encode_canonical_body(&with_field).unwrap();
    assert_eq!(
        encode_canonical_body(&decode_canonical_body::<RecoveryMetadata>(&raw).unwrap()).unwrap(),
        raw
    );

    let mut oversized = metadata();
    oversized
        .ext
        .unknown
        .push(8, vec![0; RECOVERY_METADATA_EXT_BYTES]);
    assert!(matches!(
        encode_canonical_body(&oversized),
        Err(CanonicalWireError::ExtensionTooLarge { .. })
    ));
}

#[test]
fn future_contact_states_do_not_block_recovery_metadata() {
    let mut metadata = metadata();
    let mut contact = RecoveryContactSummary {
        peer: AccountId::from_bytes([2; 32]),
        name: BoundedBytes::new(b"known".to_vec()).unwrap(),
        bootstrap: None,
        state: RecoveryContactState::ACTIVE,
        ext: Default::default(),
    };
    let known = CanonicalBytes::from_value(&contact).unwrap();
    contact.peer = AccountId::from_bytes([3; 32]);
    contact.state = RecoveryContactState::from_code(77).unwrap();
    let unknown_contact = future(&contact);
    metadata.contacts = BoundedVec::new(vec![known, unknown_contact.clone()]).unwrap();
    let raw = encode_canonical_body(&metadata).unwrap();
    let decoded = decode_canonical_body::<RecoveryMetadata>(&raw).unwrap();
    assert_eq!(decoded.mailbox.decode().unwrap().mrs, [2; 32]);
    assert_eq!(
        decoded.contacts.as_slice()[0].decode().unwrap().state,
        RecoveryContactState::ACTIVE
    );
    assert!(matches!(
        decoded.contacts.as_slice()[1].decode(),
        Err(CanonicalWireError::Unknown(_))
    ));
    assert_eq!(
        decoded.contacts.as_slice()[1].as_bytes(),
        unknown_contact.as_bytes()
    );
    assert_eq!(encode_canonical_body(&decoded).unwrap(), raw);
}

#[test]
fn unknown_contact_never_hides_malformed_identity_or_unknown_sibling_container() {
    let contact = RecoveryContactSummary {
        peer: AccountId::from_bytes([0; 32]),
        name: BoundedBytes::new(vec![]).unwrap(),
        bootstrap: None,
        state: RecoveryContactState::from_code(77).unwrap(),
        ext: Default::default(),
    };
    let mut raw = postcard::to_allocvec(&contact).unwrap();
    raw.pop();
    assert!(matches!(
        CanonicalBytes::<RecoveryContactSummary, 688>::from_bytes_preserving_unknown(raw),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
    let mut metadata = metadata();
    metadata.ext.unknown.push(3, vec![9]);
    let raw = encode_canonical_body(&metadata).unwrap();
    assert!(matches!(
        decode_canonical_body::<RecoveryMetadata>(&raw),
        Err(CanonicalWireError::Unknown(_))
    ));
}

#[test]
fn unknown_contact_never_hides_a_malformed_later_sibling() {
    let mut metadata = metadata();
    let mut contact = RecoveryContactSummary {
        peer: AccountId::from_bytes([1; 32]),
        name: BoundedBytes::new(vec![]).unwrap(),
        bootstrap: None,
        state: RecoveryContactState::from_code(77).unwrap(),
        ext: Default::default(),
    };
    let unknown = future(&contact);
    contact.peer = AccountId::from_bytes([0; 32]);
    let mut malformed = postcard::to_allocvec(&contact).unwrap();
    malformed.pop();
    let framed = postcard::to_allocvec(&BoundedBytes::<688>::new(malformed).unwrap()).unwrap();
    let malformed = postcard::from_bytes(&framed).unwrap();
    metadata.contacts = BoundedVec::new(vec![unknown, malformed]).unwrap();
    assert!(matches!(
        encode_canonical_body(&metadata),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn synced_rosters_and_grants_each_require_distinct_store_ids() {
    use crate::mailbox::{control_tests, grants::StoreGrantState};
    let mut state = metadata().mailbox.decode().unwrap();
    let roster = CanonicalBytes::from_value(&control_tests::roster()).unwrap();
    let grants = CanonicalBytes::from_value(&StoreGrantState {
        store_id: roster.decode().unwrap().store_id,
        updates: BoundedVec::new(vec![]).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    state.rosters = BoundedVec::new(vec![roster.clone()]).unwrap();
    state.grants = BoundedVec::new(vec![grants.clone()]).unwrap();
    // The same store belongs in both collections; duplicates within either do not.
    assert!(encode_canonical_body(&state).is_ok());
    let mut duplicate = state.clone();
    duplicate.rosters = BoundedVec::new(vec![roster.clone(), roster]).unwrap();
    assert!(encode_canonical_body(&duplicate).is_err());
    state.grants = BoundedVec::new(vec![grants.clone(), grants]).unwrap();
    assert!(encode_canonical_body(&state).is_err());
}

#[test]
fn synced_retained_secrets_require_distinct_epochs() {
    use crate::mailbox::sync_types::RetainedSecret;
    let mut state = metadata().mailbox.decode().unwrap();
    let secret = CanonicalBytes::from_value(&RetainedSecret {
        mrs: [3; 32],
        epoch: 2,
        last_not_after: 9000,
        ext: Default::default(),
    })
    .unwrap();
    state.retained = BoundedVec::new(vec![secret.clone()]).unwrap();
    assert!(encode_canonical_body(&state).is_ok());
    state.retained = BoundedVec::new(vec![secret.clone(), secret]).unwrap();
    assert!(encode_canonical_body(&state).is_err());
}

#[test]
fn synced_received_tickets_require_distinct_peers() {
    use crate::{
        ids::DeviceId,
        mailbox::{
            sync_types::ReceivedTicket,
            ticket::{ContactTicket, StoreTicket},
        },
    };
    let mut state = metadata().mailbox.decode().unwrap();
    let store = StoreTicket {
        store_id: StoreId::from_bytes([1; 16]),
        grant_id: GrantId::from_bytes([2; 16]),
        grant_revision: 1,
        write_seed: [3; 32],
        outer_key: [4; 32],
        epoch: 1,
        copy_key: [5; 32],
        retention_seconds: 3600,
        ext: Default::default(),
    };
    let ticket = ContactTicket {
        stores: BoundedVec::new(vec![CanonicalBytes::from_value(&store).unwrap()]).unwrap(),
        issuer_device: DeviceId::from_bytes([6; 32]),
        issuer_generation: 1,
        signature: Ed25519Signature::from_bytes([7; 64]),
        ext: Default::default(),
    };
    let received = CanonicalBytes::from_value(&ReceivedTicket {
        peer: AccountId::from_bytes([8; 32]),
        ticket: CanonicalBytes::from_value(&ticket).unwrap(),
        authority: state.own_authority.clone(),
        ext: Default::default(),
    })
    .unwrap();
    state.received = BoundedVec::new(vec![received.clone()]).unwrap();
    assert!(encode_canonical_body(&state).is_ok());
    state.received = BoundedVec::new(vec![received.clone(), received]).unwrap();
    assert!(encode_canonical_body(&state).is_err());
}

/// Rank 35: the account's Space directory rides in the metadata's extension region and comes
/// back exactly; a metadata without it carries no region bytes for it.
#[test]
fn the_space_directory_round_trips_in_the_metadata_extension_region() {
    use crate::space_recovery::{SpaceRecoveryDirectory, SpaceRecoveryEntry};
    let plain = encode_canonical_body(&metadata()).unwrap();
    let mut with_spaces = metadata();
    let directory = SpaceRecoveryDirectory::from_entries(vec![SpaceRecoveryEntry {
        room_id: crate::ids::RoomId::from_bytes([5; 32]),
        membership_operation_id: crate::ids::RoomOperationId::from_bytes([6; 32]),
        kind: crate::room_scoped_control::SpaceKind::SPACE,
        joined_at_ms: 7,
        hints: BoundedVec::new(vec![]).unwrap(),
    }])
    .unwrap();
    with_spaces.ext.spaces = Some(CanonicalBytes::from_value(&directory).unwrap());
    let raw = encode_canonical_body(&with_spaces).unwrap();
    assert!(raw.len() > plain.len());
    let decoded = decode_canonical_body::<RecoveryMetadata>(&raw).unwrap();
    assert_eq!(decoded.ext.spaces.unwrap().decode().unwrap(), directory);
    assert!(
        decode_canonical_body::<RecoveryMetadata>(&plain)
            .unwrap()
            .ext
            .spaces
            .is_none()
    );
}

/// RT-12: the newest backup version rides in the metadata's extension region and comes back
/// exactly; a metadata without it carries none.
#[test]
fn the_newest_backup_anchor_round_trips_in_the_metadata_extension_region() {
    let version = crate::account_backup::AccountBackupVersion {
        counter: 41,
        author_device_id: crate::ids::DeviceId::from_bytes([9; 32]),
    };
    let mut anchored = metadata();
    anchored.ext.newest_backup = Some(version);
    let raw = encode_canonical_body(&anchored).unwrap();
    let decoded = decode_canonical_body::<RecoveryMetadata>(&raw).unwrap();
    assert_eq!(decoded.ext.newest_backup, Some(version));
    assert!(decoded.ext.unknown.is_empty());
    let plain = encode_canonical_body(&metadata()).unwrap();
    assert_eq!(
        decode_canonical_body::<RecoveryMetadata>(&plain)
            .unwrap()
            .ext
            .newest_backup,
        None
    );
}
