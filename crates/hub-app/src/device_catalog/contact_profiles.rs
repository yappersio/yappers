//! Test round #13: contacts' signed profile cards ride the sibling catalog exchange, so a new or
//! restored device shows its friends' names and photos at once. The requester names the revision
//! it caches per contact; the responder answers with the cards it holds newer or the requester
//! lacks. The cards are the contacts' own, device-signed: the requester checks each against the
//! contact's governance exactly as a pushed card ([`crate::ProfileSearchUseCases`]).

use std::collections::BTreeMap;

use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    device_catalog::{CatalogProfileRevision, CatalogProfileRevisions},
    ids::AccountId,
    limits::PROFILE_CARD_BYTES,
    profile_card::ProfileCard,
    wire::ContactState,
};
use hub_store::ProfileCachePutOutcome;

use crate::HubApp;

/// Each accepted contact's cached profile card, by account.
fn cached_cards(
    app: &HubApp,
    local: AccountId,
) -> Result<BTreeMap<AccountId, ProfileCard>, crate::DeviceCatalogError> {
    let view = app.current_account_view(local)?;
    let mut cards = BTreeMap::new();
    for contact in view.snapshot.id_body.contacts.as_slice() {
        if contact.state != ContactState::ACCEPTED {
            continue;
        }
        // A local cache row that does not read is a card this device lacks.
        if let Ok(Some(snapshot)) = app.store().profile_cache().get(local, contact.peer_account) {
            cards.insert(contact.peer_account, snapshot.card().clone());
        }
    }
    Ok(cards)
}

/// What a requesting sibling names: its cached revision per accepted contact. None (the field
/// left out, so no cards come) while this device has no account view, as a joiner before its
/// first sync.
pub(super) fn known_revisions(app: &HubApp, local: AccountId) -> Option<CatalogProfileRevisions> {
    let known = cached_cards(app, local)
        .ok()?
        .into_iter()
        .map(|(account_id, card)| CatalogProfileRevision {
            account_id,
            profile_revision: card.unsigned.profile_revision,
        })
        .take(hub_core::device_catalog::MAX_CATALOG_PROFILE_REVISIONS)
        .collect();
    CatalogProfileRevisions::new(known).ok()
}

/// The cards the responder holds that `known` lacks or holds at an older revision.
pub(crate) fn cards_for(
    app: &HubApp,
    local: AccountId,
    known: &CatalogProfileRevisions,
) -> Result<Vec<BoundedBytes<PROFILE_CARD_BYTES>>, crate::DeviceCatalogError> {
    let known: BTreeMap<AccountId, u64> = known
        .as_slice()
        .iter()
        .map(|entry| (entry.account_id, entry.profile_revision))
        .collect();
    let mut cards = Vec::new();
    for (account, card) in cached_cards(app, local)? {
        if known
            .get(&account)
            .is_some_and(|revision| *revision >= card.unsigned.profile_revision)
        {
            continue;
        }
        cards.push(BoundedBytes::new(encode_canonical_body(&card)?)?);
    }
    Ok(cards)
}

/// Caches the cards a sibling sent, each verified against its contact's governance; one that
/// does not verify here yet (an older manifest, say) is skipped. Returns how many changed.
pub(crate) fn adopt_cards(
    app: &HubApp,
    local: AccountId,
    cards: &[ProfileCard],
    now_ms: u64,
) -> usize {
    let mut changed = 0;
    for card in cards {
        match app
            .profile_search()
            .cache_peer_profile_card(local, card, now_ms)
        {
            Ok(ProfileCachePutOutcome::Inserted | ProfileCachePutOutcome::Updated) => changed += 1,
            Ok(ProfileCachePutOutcome::AlreadyPresent) => {}
            Err(error) => {
                tracing::debug!(?error, "account sync: a contact's profile card was skipped");
            }
        }
    }
    changed
}

/// The canonical cards of a response, any that do not decode dropped.
pub(super) fn decode_cards(cards: Vec<BoundedBytes<PROFILE_CARD_BYTES>>) -> Vec<ProfileCard> {
    cards
        .iter()
        .filter_map(|card| decode_canonical_body(card.as_slice()).ok())
        .collect()
}
