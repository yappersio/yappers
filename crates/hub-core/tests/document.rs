use std::{collections::BTreeMap, fmt::Write as _};

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    document::{
        PersistedDocumentDescriptor, RelationshipDocumentIdBody, SyncDocumentDescriptor,
        derive_relationship_document_id,
    },
    domains::IdentifierDomain,
    governance::{DocumentIdBody, ScopeIdBody, derive_document_id, derive_scope_id},
    ids::AccountId,
    limits::DOCUMENT_DESCRIPTOR_BYTES,
    wire::{DocumentKind, SyncDocumentDescriptorKind, WireVersion},
};

const GOLDEN: &str = include_str!("../../../testdata/wire-protocol/document-vectors.txt");

#[test]
fn checked_in_document_vectors_are_exact() {
    let expected = parse_vectors(GOLDEN);
    let actual = vectors();
    assert_eq!(expected.len(), actual.len());
    for (name, bytes) in actual {
        assert_eq!(
            expected.get(name).unwrap(),
            &bytes,
            "vector changed: {name}"
        );
    }
    assert_eq!(DOCUMENT_DESCRIPTOR_BYTES, 1_024);
}

#[test]
#[ignore = "manual document fixture regeneration"]
fn print_document_vectors() {
    let mut output = String::from("# Hub document descriptor vectors.\n");
    for (name, bytes) in vectors() {
        write!(output, "{name}=").unwrap();
        for byte in bytes {
            write!(output, "{byte:02x}").unwrap();
        }
        output.push('\n');
    }
    if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, output).unwrap();
    } else {
        print!("{output}");
    }
}

fn vectors() -> Vec<(&'static str, Vec<u8>)> {
    let account = account_document();
    let relationship = relationship_document();
    vec![
        (
            "relationship-id-body",
            encode_canonical_body(&relationship).unwrap(),
        ),
        (
            "relationship-document-id",
            derive_relationship_document_id(&relationship)
                .unwrap()
                .as_bytes()
                .to_vec(),
        ),
        (
            "sync-account-descriptor",
            encode_canonical_body(&SyncDocumentDescriptor::account(account.clone())).unwrap(),
        ),
        (
            "sync-relationship-descriptor",
            encode_canonical_body(&SyncDocumentDescriptor::relationship(relationship.clone()))
                .unwrap(),
        ),
        (
            "persisted-account-descriptor",
            encode_canonical_body(&PersistedDocumentDescriptor::account(account)).unwrap(),
        ),
        (
            "persisted-relationship-descriptor",
            encode_canonical_body(&PersistedDocumentDescriptor::relationship(relationship))
                .unwrap(),
        ),
        (
            "descriptor-max-bytes",
            (DOCUMENT_DESCRIPTOR_BYTES as u32).to_be_bytes().to_vec(),
        ),
    ]
}

fn parse_vectors(input: &str) -> BTreeMap<&str, Vec<u8>> {
    input
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (name, hex) = line.split_once('=').unwrap();
            assert_eq!(hex.len() % 2, 0);
            let bytes = (0..hex.len())
                .step_by(2)
                .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
                .collect();
            (name, bytes)
        })
        .collect()
}

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn account_document() -> DocumentIdBody {
    let owner = account(1);
    DocumentIdBody {
        version: WireVersion::new(),
        scope_id: derive_scope_id(&ScopeIdBody::account(owner)).unwrap(),
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    }
}

fn relationship_document() -> RelationshipDocumentIdBody {
    RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: account(1),
        peer_account: account(2),
        generation: 1,
    }
}

#[test]
fn relationship_document_id_uses_exact_domain_and_canonical_body() {
    let body = relationship_document();
    let canonical = encode_canonical_body(&body).unwrap();
    let expected = blake3::derive_key(IdentifierDomain::RelationshipDocument.as_str(), &canonical);

    assert_eq!(
        derive_relationship_document_id(&body).unwrap().into_bytes(),
        expected
    );
    assert_eq!(
        decode_canonical_body::<RelationshipDocumentIdBody>(&canonical).unwrap(),
        body
    );
}

#[test]
fn descriptor_kinds_bind_exactly_one_body_and_preserve_ids() {
    let account_body = account_document();
    let relationship_body = relationship_document();
    let account_id = derive_document_id(&account_body).unwrap();
    let relationship_id = derive_relationship_document_id(&relationship_body).unwrap();

    let sync_account = SyncDocumentDescriptor::account(account_body.clone());
    let sync_relationship = SyncDocumentDescriptor::relationship(relationship_body.clone());
    let persisted_account = PersistedDocumentDescriptor::account(account_body);
    let persisted_relationship = PersistedDocumentDescriptor::relationship(relationship_body);

    assert_eq!(sync_account.derive_document_id().unwrap(), account_id);
    assert_eq!(persisted_account.derive_document_id().unwrap(), account_id);
    assert_eq!(
        sync_relationship.derive_document_id().unwrap(),
        relationship_id
    );
    assert_eq!(
        persisted_relationship.derive_document_id().unwrap(),
        relationship_id
    );
    assert_eq!(
        decode_canonical_body::<SyncDocumentDescriptor>(
            &encode_canonical_body(&sync_relationship).unwrap()
        )
        .unwrap(),
        sync_relationship
    );
    assert_eq!(
        decode_canonical_body::<PersistedDocumentDescriptor>(
            &encode_canonical_body(&persisted_account).unwrap()
        )
        .unwrap(),
        persisted_account
    );
}

#[test]
fn malformed_descriptor_selection_and_relationship_shape_fail_closed() {
    let account_body = account_document();
    let relationship_body = relationship_document();
    let both = SyncDocumentDescriptor {
        version: hub_core::wire::WireVersion::new(),
        descriptor_kind: SyncDocumentDescriptorKind::ACCOUNT,
        account: Some(account_body),
        relationship: Some(relationship_body.clone()),
    };
    let missing = PersistedDocumentDescriptor {
        version: hub_core::wire::WireVersion::new(),
        descriptor_kind: SyncDocumentDescriptorKind::RELATIONSHIP,
        account: None,
        relationship: None,
    };
    let same_peer = RelationshipDocumentIdBody {
        peer_account: relationship_body.owner_account,
        ..relationship_body.clone()
    };
    let wrong_generation = RelationshipDocumentIdBody {
        generation: 2,
        ..relationship_body
    };

    assert!(encode_canonical_body(&both).is_err());
    assert!(encode_canonical_body(&missing).is_err());
    assert!(encode_canonical_body(&same_peer).is_err());
    assert!(encode_canonical_body(&wrong_generation).is_err());
    assert_eq!(SyncDocumentDescriptorKind::ACCOUNT.code(), 1);
    assert_eq!(SyncDocumentDescriptorKind::RELATIONSHIP.code(), 2);
    let future = SyncDocumentDescriptorKind::from_code(3).unwrap();
    assert!(!future.is_known());
    assert_eq!(future.code(), 3);
    let unknown_document = SyncDocumentDescriptor {
        version: WireVersion::new(),
        descriptor_kind: future,
        account: None,
        relationship: None,
    };
    assert_eq!(
        decode_canonical_body::<SyncDocumentDescriptor>(
            &encode_canonical_body(&unknown_document).unwrap()
        )
        .unwrap(),
        unknown_document,
        "a later document kind decodes so a sibling can answer SESSION_ERROR"
    );
}

#[test]
fn account_and_relationship_document_domains_cannot_collide_by_reuse() {
    let account_id = derive_document_id(&account_document()).unwrap();
    let relationship_id = derive_relationship_document_id(&relationship_document()).unwrap();

    assert_ne!(account_id, relationship_id);
}
