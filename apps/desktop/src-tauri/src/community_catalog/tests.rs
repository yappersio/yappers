use std::sync::{Arc, Mutex};

use reqwest::Url;

use super::format::KnownPin;
use super::format::tests::{NOW, catalog_json, keys, operator_mailboxes, relay, sign};
use super::*;

/// A fake network that serves fixed bytes and records every URL asked for.
#[derive(Clone, Default)]
struct FakeSource {
    catalog: Vec<u8>,
    signature: Vec<u8>,
    fail: bool,
    calls: Arc<Mutex<Vec<String>>>,
}

impl CommunityCatalogSource for FakeSource {
    async fn get(&self, url: &Url, limit: usize) -> Result<Vec<u8>, CommunityCatalogError> {
        self.calls.lock().unwrap().push(url.to_string());
        if self.fail {
            return Err(CommunityCatalogError::Offline);
        }
        let bytes = if url.path().ends_with(".sig") {
            self.signature.clone()
        } else {
            self.catalog.clone()
        };
        if bytes.len() > limit {
            return Err(CommunityCatalogError::TooLarge);
        }
        Ok(bytes)
    }
}

fn serving(bytes: Vec<u8>) -> FakeSource {
    FakeSource {
        signature: sign(&bytes),
        catalog: bytes,
        ..FakeSource::default()
    }
}

fn inputs(mode: EndpointMode, selection: Selection) -> Inputs {
    Inputs {
        mode,
        now_ms: NOW * 1000,
        keys: keys(),
        known: Vec::new(),
        selection,
    }
}

async fn run_with(
    source: &FakeSource,
    stored: StoredCache,
    trigger: Trigger,
    inputs: &Inputs,
) -> Refreshed {
    let source = source.clone();
    refresh(move || Ok(source), stored, trigger, inputs).await
}

fn relay_urls(view: &CommunityCatalogView) -> Vec<&str> {
    view.relays.iter().map(|relay| relay.url.as_str()).collect()
}

#[tokio::test]
async fn privacy_mode_and_the_local_network_never_fetch_directly() {
    let source = serving(catalog_json(
        NOW - 1,
        vec![relay("a", "https://a.example.org")],
        vec![],
    ));
    for mode in [EndpointMode::RelayOnly, EndpointMode::LocalOnly] {
        for trigger in [Trigger::Open, Trigger::Manual, Trigger::Background] {
            let mut constructed = false;
            let refreshed = refresh(
                || {
                    constructed = true;
                    Ok(source.clone())
                },
                StoredCache::default(),
                trigger,
                &inputs(mode, Selection::default()),
            )
            .await;
            assert!(!constructed, "no client is even built in {mode:?}");
            assert!(refreshed.view.privacy_blocked);
            assert!(!refreshed.changed);
        }
    }
    assert!(source.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn privacy_mode_still_shows_the_cached_list() {
    let source = serving(catalog_json(
        NOW - 1,
        vec![relay("a", "https://a.example.org")],
        vec![],
    ));
    let fetched = run_with(
        &source,
        StoredCache::default(),
        Trigger::Manual,
        &inputs(EndpointMode::Public, Selection::default()),
    )
    .await;
    assert!(fetched.changed);
    let private = run_with(
        &source,
        fetched.stored,
        Trigger::Manual,
        &inputs(EndpointMode::RelayOnly, Selection::default()),
    )
    .await;
    assert_eq!(relay_urls(&private.view), ["https://a.example.org/"]);
    assert!(private.view.privacy_blocked);
    assert_eq!(
        source.calls.lock().unwrap().len(),
        2,
        "only the standard-mode fetch ran"
    );
}

#[tokio::test]
async fn a_failed_bad_or_older_fetch_keeps_the_cache() {
    let public = inputs(EndpointMode::Public, Selection::default());
    let good = serving(catalog_json(
        NOW - 10,
        vec![relay("a", "https://a.example.org")],
        vec![],
    ));
    let first = run_with(&good, StoredCache::default(), Trigger::Manual, &public).await;
    let cache = first.stored;

    let offline = FakeSource {
        fail: true,
        ..FakeSource::default()
    };
    let after = run_with(&offline, cache.clone(), Trigger::Manual, &public).await;
    assert!(!after.changed);
    assert_eq!(after.view.error, Some("offline"));
    assert_eq!(relay_urls(&after.view), ["https://a.example.org/"]);

    let mut unsigned = serving(catalog_json(NOW - 5, vec![], vec![]));
    unsigned.signature = b"00".to_vec();
    let after = run_with(&unsigned, cache.clone(), Trigger::Manual, &public).await;
    assert!(!after.changed);
    assert_eq!(after.view.error, Some("bad_signature"));
    assert_eq!(relay_urls(&after.view), ["https://a.example.org/"]);

    let mut oversized = catalog_json(NOW - 5, vec![], vec![]);
    oversized.resize(format::MAX_CATALOG_BYTES + 1, b' ');
    let after = run_with(&serving(oversized), cache.clone(), Trigger::Manual, &public).await;
    assert!(!after.changed);
    assert_eq!(after.view.error, Some("too_large"));

    let older = serving(catalog_json(NOW - 20, vec![], vec![]));
    let after = run_with(&older, cache.clone(), Trigger::Manual, &public).await;
    assert!(!after.changed);
    assert_eq!(after.view.error, Some("stale"));
    assert_eq!(relay_urls(&after.view), ["https://a.example.org/"]);
}

#[tokio::test]
async fn a_tampered_cache_is_ignored_and_the_app_shows_no_list() {
    let public = inputs(EndpointMode::Public, Selection::default());
    let good = serving(catalog_json(
        NOW - 10,
        vec![relay("a", "https://a.example.org")],
        vec![],
    ));
    let mut cache = run_with(&good, StoredCache::default(), Trigger::Manual, &public)
        .await
        .stored;
    cache.catalog = cache
        .catalog
        .map(|text| text.replace("a.example.org", "evil.example.org"));
    let view = run_with(&good, cache, Trigger::None, &public).await.view;
    assert!(view.relays.is_empty());
    assert_eq!(view.fetched_at_ms, None);
}

#[tokio::test]
async fn opening_a_screen_fetches_hourly_and_the_background_daily() {
    let public = inputs(EndpointMode::Public, Selection::default());
    let source = serving(catalog_json(NOW - 10, vec![], vec![]));
    let mut cache = run_with(&source, StoredCache::default(), Trigger::Open, &public)
        .await
        .stored;
    assert_eq!(source.calls.lock().unwrap().len(), 2);
    for trigger in [Trigger::None, Trigger::Open, Trigger::Background] {
        run_with(&source, cache.clone(), trigger, &public).await;
    }
    assert_eq!(
        source.calls.lock().unwrap().len(),
        2,
        "a fresh cache is not fetched again"
    );
    cache.fetched_at_ms = public.now_ms - OPEN_REFRESH_MS;
    run_with(&source, cache.clone(), Trigger::Background, &public).await;
    assert_eq!(
        source.calls.lock().unwrap().len(),
        2,
        "the background waits a day"
    );
    run_with(&source, cache.clone(), Trigger::Open, &public).await;
    assert_eq!(source.calls.lock().unwrap().len(), 4);
    cache.fetched_at_ms = public.now_ms - BACKGROUND_REFRESH_MS;
    run_with(&source, cache, Trigger::Background, &public).await;
    assert_eq!(source.calls.lock().unwrap().len(), 6);
}

#[tokio::test]
async fn a_selected_entry_a_newer_list_drops_stays_shown_as_no_longer_listed() {
    let selection = Selection {
        relays: vec!["https://b.example.org/".to_owned()],
        mailboxes: Vec::new(),
    };
    let public = inputs(EndpointMode::Public, selection);
    let first = serving(catalog_json(
        NOW - 10,
        vec![
            relay("a", "https://a.example.org"),
            relay("b", "https://b.example.org"),
        ],
        operator_mailboxes(),
    ));
    let cache = run_with(&first, StoredCache::default(), Trigger::Manual, &public)
        .await
        .stored;
    let second = serving(catalog_json(
        NOW - 5,
        vec![relay("c", "https://c.example.org")],
        vec![],
    ));
    let after = run_with(&second, cache, Trigger::Manual, &public).await;
    assert_eq!(relay_urls(&after.view), ["https://c.example.org/"]);
    let retired: Vec<_> = after
        .view
        .retired_relays
        .iter()
        .map(|relay| relay.id.as_str())
        .collect();
    assert_eq!(retired, ["b"], "selected b stays; unselected a goes");
    assert!(
        after.view.retired_mailboxes.is_empty(),
        "no mailbox was selected"
    );

    // Still retired after another refresh of the same list, and gone once unselected.
    let again = run_with(&second, after.stored.clone(), Trigger::Manual, &public).await;
    assert_eq!(again.view.retired_relays.len(), 1);
    let unselected = inputs(EndpointMode::Public, Selection::default());
    let view = run_with(&second, after.stored, Trigger::None, &unselected)
        .await
        .view;
    assert!(view.retired_relays.is_empty());
}

#[tokio::test]
async fn a_selected_mailbox_dropped_from_the_list_stays_shown() {
    let mailboxes = operator_mailboxes();
    let eu = mailboxes[0]["store_id"].as_str().unwrap().to_owned();
    let public = inputs(
        EndpointMode::Public,
        Selection {
            relays: Vec::new(),
            mailboxes: vec![eu.clone()],
        },
    );
    let first = serving(catalog_json(NOW - 10, vec![], mailboxes.clone()));
    let cache = run_with(&first, StoredCache::default(), Trigger::Manual, &public)
        .await
        .stored;
    let second = serving(catalog_json(NOW - 5, vec![], vec![mailboxes[1].clone()]));
    let view = run_with(&second, cache, Trigger::Manual, &public)
        .await
        .view;
    assert_eq!(view.mailboxes.len(), 1);
    assert_eq!(view.retired_mailboxes.len(), 1);
    assert_eq!(view.retired_mailboxes[0].store_id, eu);
}

#[test]
fn the_view_serializes_mailbox_sources_in_the_settings_shape() {
    let bytes = catalog_json(NOW - 1, vec![], operator_mailboxes());
    let list = verify_catalog(&bytes, &sign(&bytes), &keys(), NOW, 0, &[]).unwrap();
    let view = view(
        &StoredCache::default(),
        Some(&list),
        &inputs(EndpointMode::Public, Selection::default()),
        false,
        None,
    );
    let json = serde_json::to_value(&view).unwrap();
    let source = &json["mailboxes"][0]["source"];
    assert!(source["storeId"].is_array());
    assert!(source["serviceKey"].is_array());
    assert!(source["catalogEntry"].is_array());
    assert_eq!(json["mailboxes"][0]["access"], "public");
}

#[tokio::test]
async fn an_expired_cache_still_refuses_an_older_list() {
    let public = inputs(EndpointMode::Public, Selection::default());
    let first = serving(catalog_json(
        NOW - 10,
        vec![relay("a", "https://a.example.org")],
        vec![],
    ));
    let cache = run_with(&first, StoredCache::default(), Trigger::Manual, &public)
        .await
        .stored;
    // A year on, the cached list has expired; an older signed list with a later expiry is a replay.
    let later = Inputs {
        now_ms: (NOW + 365 * 24 * 60 * 60) * 1000,
        ..public.clone()
    };
    let replay = serde_json::to_vec(&serde_json::json!({
        "version": 1,
        "generated_at": NOW - 20,
        "expires_at": NOW + 380 * 24 * 60 * 60,
        "relays": [relay("old", "https://old.example.org")],
    }))
    .unwrap();
    let after = run_with(&serving(replay), cache, Trigger::Manual, &later).await;
    assert_eq!(after.view.error, Some("stale"));
    assert!(after.view.relays.is_empty());
}

#[tokio::test]
async fn a_store_once_trusted_keeps_its_key_after_the_choice_moves_on() {
    let eu = operator_mailboxes()[0].clone();
    let pinned = KnownPin {
        store_id: eu["store_id"].as_str().unwrap().to_owned(),
        service_key: "07".repeat(32),
    };
    let mut before = inputs(EndpointMode::Public, Selection::default());
    before.known = vec![pinned.clone()];
    let list = serving(catalog_json(NOW - 10, vec![], operator_mailboxes()));
    let first = run_with(&list, StoredCache::default(), Trigger::Manual, &before).await;
    assert_eq!(
        first.view.mailboxes.len(),
        1,
        "eu-1 under another key is dropped"
    );
    assert!(first.stored.pins.contains(&pinned));
    // The account no longer uses that store: its key is still remembered.
    let after = inputs(EndpointMode::Public, Selection::default());
    let second = run_with(&list, first.stored, Trigger::Manual, &after).await;
    let ids: Vec<_> = second
        .view
        .mailboxes
        .iter()
        .map(|entry| entry.id.as_str())
        .collect();
    assert_eq!(ids, ["yappers-us-1"]);
}

#[tokio::test]
async fn a_retired_mailbox_keeps_its_key_pinned() {
    let mailboxes = operator_mailboxes();
    let eu = mailboxes[0]["store_id"].as_str().unwrap().to_owned();
    let selected = inputs(
        EndpointMode::Public,
        Selection {
            relays: Vec::new(),
            mailboxes: vec![eu.clone()],
        },
    );
    let first = serving(catalog_json(NOW - 10, vec![], mailboxes.clone()));
    let cache = run_with(&first, StoredCache::default(), Trigger::Manual, &selected)
        .await
        .stored;
    let second = serving(catalog_json(NOW - 5, vec![], vec![mailboxes[1].clone()]));
    let after = run_with(&second, cache, Trigger::Manual, &selected).await;
    assert!(after.stored.pins.iter().any(|pin| pin.store_id == eu));
}
