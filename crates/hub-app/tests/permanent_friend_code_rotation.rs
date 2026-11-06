//! S7: once the owner replaces the permanent friend code, the old code stops resolving at once
//! (its record 0 is overwritten with the retired-code record), and a former holder cannot keep
//! it resolvable by republishing the chunks it captured: their signed expiry runs out within
//! `LOOKUP_TICKET_LIFETIME_MS`. All registry operations are in memory; no sockets or external
//! services are used.

use hub_app::{HubApp, ShortCodeUseError};
use hub_core::{
    bounded::BoundedBytes, friend_invite::FriendInvite, mailbox::request::FriendDiscovery,
};
use hub_crypto::short_ticket_chunk_count;
use hub_net::short_code_registry::{MemoryShortCodeRegistry, ShortCodeRegistry};
use hub_store::mailbox::test_support::{Fixture, owner_image};

#[tokio::test]
async fn rotated_permanent_code_cannot_be_kept_resolvable_by_its_former_holder() {
    const NOW: u64 = 1_800_000_000_000;
    let f = Fixture::new();
    let image = owner_image(&f, 1, 1, 1);
    let invite = FriendInvite::new(&FriendDiscovery {
        account_id: f.local.account(),
        name: BoundedBytes::new(b"Owner".to_vec()).unwrap(),
        ext: hub_core::mailbox::request::FriendDiscoveryExtensions {
            mailbox: Some(hub_core::mailbox::request::MailboxDiscovery {
                bootstrap: image.root_bootstrap,
                authority: image.own_authority,
                ext: Default::default(),
            }),
            ..Default::default()
        },
    })
    .unwrap();
    drop(f.store);
    let app = HubApp::open(Some(f.directory.path())).unwrap();
    let registry = MemoryShortCodeRegistry::default();
    let old = app
        .short_codes()
        .permanent_friend_code(&registry, &invite, NOW)
        .await
        .unwrap();

    // The holder needs only the shared code and its publicly retrievable ciphertext chunks.
    let first = registry
        .resolve(&old.record_seed(0))
        .await
        .unwrap()
        .unwrap();
    let count = short_ticket_chunk_count(&first).unwrap();
    let mut captured = vec![first];
    for index in 1..count {
        captured.push(
            registry
                .resolve(&old.record_seed(index as u8))
                .await
                .unwrap()
                .unwrap(),
        );
    }
    let replacement = app
        .short_codes()
        .rotate_permanent_friend_code(&registry, &invite, NOW + 1)
        .await
        .unwrap();
    assert_ne!(old, replacement);
    assert!(
        matches!(
            app.short_codes()
                .resolve(&registry, &old.encode(), NOW + 1)
                .await,
            Err(ShortCodeUseError::NotFound)
        ),
        "the retired code reads as no record right after the rotation"
    );

    // Model relay expiry: only the owner's replacement is republished.
    registry.clear();
    app.short_codes()
        .republish(&registry, NOW + 2)
        .await
        .unwrap();
    assert!(
        app.short_codes()
            .resolve(&registry, &replacement.encode(), NOW + 2)
            .await
            .is_ok(),
        "the replacement code must remain resolvable after owner republishing"
    );
    assert!(matches!(
        app.short_codes()
            .resolve(&registry, &old.encode(), NOW + 2)
            .await,
        Err(ShortCodeUseError::NotFound)
    ));

    // No publisher key is used here. The former holder can re-sign the unchanged chunks.
    for (index, chunk) in captured.iter().enumerate() {
        registry
            .publish(&old.record_seed(index as u8), chunk)
            .await
            .unwrap();
    }
    let resolved = app
        .short_codes()
        .resolve(
            &registry,
            &old.encode(),
            NOW + hub_crypto::LOOKUP_TICKET_LIFETIME_MS + 1,
        )
        .await;
    assert!(
        matches!(resolved, Err(ShortCodeUseError::Expired)),
        "a replayed ticket of the replaced code expires within the lookup window: {resolved:?}"
    );
}
