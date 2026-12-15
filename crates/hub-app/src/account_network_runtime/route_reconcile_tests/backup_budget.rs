//! Real signed friendship bundles exercise the production backup budget at product caps.
use super::*;
use hub_core::{
    account_state_export::{
        ACCOUNT_STATE_EXPORT_SCHEMA, AccountStateExport, ExportContact, ExportContactReachability,
        ExportPreferenceDocument, ExportPreferences, ExportRelationship,
    },
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{RoomId, RoomOperationId},
    view::SpaceDirectoryView,
};

#[test]
fn three_thousand_friends_and_one_thousand_twenty_four_spaces_always_fit_the_sealed_backup() {
    let fixture = Fixture::new();
    let local = fixture.identity.account_id();
    #[cfg(windows)]
    let root = fixture
        .app
        .store()
        .vault()
        .unlock_root_windows(hub_store::VaultKey::new(
            local,
            hub_crypto::VaultRecordKind::Root,
        ))
        .unwrap();
    #[cfg(not(windows))]
    let root = fixture
        .app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(local, hub_crypto::VaultRecordKind::Root),
            &hub_crypto::VaultPassword::new("route fixture password"),
            0,
        )
        .unwrap();
    let empty = fixture
        .app
        .export_account_state(
            Some(&root),
            ExportPreferences {
                language: BoundedString::new("en".into()).unwrap(),
                theme: BoundedString::new("dark".into()).unwrap(),
                requests_with_code: None,
                requests_from_spaces: None,
                protect_trusted_friends: None,
                nicknames: Default::default(),
                spaces: Default::default(),
                desktop_documents: Default::default(),
                ext: Default::default(),
            },
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    let mut snapshot: AccountStateExport =
        decode_canonical_body(&root.open_account_backup(empty.bytes()).unwrap()).unwrap();
    let manifest = fixture
        .app
        .current_manifest_authority(local)
        .unwrap()
        .manifest()
        .manifest_id;
    let mut relationships = Vec::new();
    let mut contacts = Vec::new();
    let mut routes = Vec::new();
    let mut activity = std::collections::HashMap::new();
    for n in 0..3_000 {
        let peer = Peer::new(n);
        let account = peer.root.account_id();
        let request_id = FriendRequestId::from_bytes([1; 16]);
        let request = request::signed(&peer, local, request_id);
        let requested_id =
            hub_core::relationship_publication::derive_relationship_mailbox_request_id(&request)
                .unwrap();
        let accepted = event(
            &fixture.device,
            local,
            account,
            manifest,
            RelationshipEventKind::CONTACT_ACCEPTED,
            encode_canonical_body(&RelationshipContactAccepted {
                ext: Default::default(),
                version: WireVersion::new(),
                request_id,
                peer_account: account,
                requested_event_id: requested_id,
            })
            .unwrap(),
            vec![requested_id],
        );
        relationships.push(ExportRelationship {
            descriptor: hub_core::document::RelationshipDocumentIdBody {
                version: WireVersion::new(),
                owner_account: local,
                peer_account: account,
                generation: 1,
            },
            records: BoundedVec::new(vec![
                RelationshipDocumentRecord::mailbox_request(&request).unwrap(),
                RelationshipDocumentRecord::relationship_event(&accepted).unwrap(),
            ])
            .unwrap(),
            peer_governance: BoundedVec::new(peer.proof.governance_operations.into_inner())
                .unwrap(),
            peer_manifests: BoundedVec::new(vec![peer.manifest]).unwrap(),
        });
        contacts.push(ExportContact {
            peer_account: account,
            state: ContactState::ACCEPTED,
            request_id: Some(request_id),
        });
        routes.push(ExportContactReachability {
            account_id: account,
            endpoints: BoundedVec::new(vec![peer.endpoint]).unwrap(),
        });
        activity.insert(account, n);
    }
    relationships.sort_by_key(|pair| pair.descriptor.peer_account);
    contacts.sort_by_key(|contact| contact.peer_account);
    routes.sort_by_key(|route| route.account_id);
    let per_friend = postcard::experimental::serialized_size(&relationships[0]).unwrap();
    let hints = routes
        .iter()
        .take(4)
        .map(|route| (route.account_id, route.endpoints.as_slice()[0]))
        .collect::<Vec<_>>();
    snapshot.spaces = BoundedVec::new(
        (1_u64..=1_024)
            .map(|n| {
                let mut id = [0; 32];
                id[..8].copy_from_slice(&n.to_be_bytes());
                SpaceDirectoryView {
                    room_id: RoomId::from_bytes(id),
                    membership_operation_id: RoomOperationId::from_bytes(id),
                    bootstrap: BoundedVec::new(hints.clone()).unwrap(),
                    joined_at_ms: 1,
                }
            })
            .collect(),
    )
    .unwrap();
    snapshot.contacts = BoundedVec::new(contacts).unwrap();
    snapshot.contact_reachability = BoundedVec::new(routes).unwrap();
    snapshot.relationships = BoundedVec::new(relationships).unwrap();
    snapshot.ext.omitted_relationships = Some(7);
    crate::account_state_export::budget::fit(&mut snapshot, &activity).unwrap();
    assert_eq!(snapshot.contacts.len(), 3_000);
    assert_eq!(snapshot.spaces.len(), 1_024);
    let saved = snapshot.relationships.len();
    // 0.0.3 review B1: friendship history takes all the room the rest leaves, not a fixed
    // 512 KiB, and whatever is left out is counted in the copy.
    assert!(
        saved > crate::account_state_export::budget::RELATIONSHIP_BYTES / per_friend,
        "only {saved} of 3000 friendship bundles kept ({per_friend} bytes each)"
    );
    assert_eq!(
        snapshot.ext.omitted_relationships.unwrap() as usize,
        7 + 3_000 - saved,
        "every bundle left out is counted"
    );
    assert!(
        snapshot
            .relationships
            .as_slice()
            .iter()
            .all(|pair| activity[&pair.descriptor.peer_account] >= (3_000 - saved) as u64)
    );
    let mut version = hub_core::account_backup::decode_account_backup(empty.bytes())
        .unwrap()
        .envelope
        .unsigned
        .metadata
        .backup_version;
    version.counter += 1;
    let bytes = root
        .seal_account_backup(
            version,
            ACCOUNT_STATE_EXPORT_SCHEMA,
            &encode_canonical_body(&snapshot).unwrap(),
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    assert!(bytes.len() < hub_core::account_backup::MAX_ACCOUNT_BACKUP_BYTES);
    println!(
        "R6B1 friendship bundle={per_friend} bytes, list+one-route={} bytes, friends=3000 spaces=1024 sealed={} bytes included={saved} waiting={}",
        postcard::experimental::serialized_size(&snapshot.contacts.as_slice()[0]).unwrap()
            + postcard::experimental::serialized_size(&snapshot.contact_reachability.as_slice()[0])
                .unwrap(),
        bytes.len(),
        3_000 - saved
    );
    let previously_omitted = snapshot.ext.omitted_relationships;
    crate::account_state_export::budget::fit(&mut snapshot, &activity).unwrap();
    assert_eq!(snapshot.ext.omitted_relationships, previously_omitted);
    // The 16 MiB cap holds the oversized low-priority documents too.
    snapshot.preferences.desktop_documents = BoundedVec::new(
        (0..8)
            .map(|n| ExportPreferenceDocument {
                key: BoundedString::new(format!("document-{n}")).unwrap(),
                value: BoundedString::new("x".repeat(512 * 1024)).unwrap(),
            })
            .collect(),
    )
    .unwrap();
    crate::account_state_export::budget::fit(&mut snapshot, &activity).unwrap();
    assert_eq!(snapshot.contacts.len(), 3_000);
    assert_eq!(snapshot.spaces.len(), 1_024);
    assert_eq!(snapshot.omitted.preferences, 0);
    assert_eq!(snapshot.preferences.desktop_documents.len(), 8);
    assert!(
        encode_canonical_body(&snapshot).unwrap().len()
            < hub_core::account_state_export::MAX_ACCOUNT_STATE_EXPORT_BYTES
    );
    // A synthetic load past 16 MiB keeps the omission order: the low-priority desktop
    // documents go, while contacts and Spaces stay.
    snapshot.preferences.desktop_documents = BoundedVec::new(
        (0..32)
            .map(|n| ExportPreferenceDocument {
                key: BoundedString::new(format!("document-{n:02}")).unwrap(),
                value: BoundedString::new("x".repeat(512 * 1024)).unwrap(),
            })
            .collect(),
    )
    .unwrap();
    crate::account_state_export::budget::fit(&mut snapshot, &activity).unwrap();
    assert_eq!(snapshot.contacts.len(), 3_000);
    assert_eq!(snapshot.spaces.len(), 1_024);
    assert!(snapshot.omitted.preferences > 0);
    assert!(snapshot.preferences.desktop_documents.is_empty());
    assert!(
        encode_canonical_body(&snapshot).unwrap().len()
            < hub_core::account_state_export::MAX_ACCOUNT_STATE_EXPORT_BYTES
    );
}
