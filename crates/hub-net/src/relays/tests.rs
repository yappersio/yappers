use std::time::Duration;

use iroh::test_utils::run_relay_server;

use super::*;

const INVALID: Result<&str, CustomRelaysError> = Err(CustomRelaysError::Invalid { index: 0 });
const SCHEME: Result<&str, CustomRelaysError> = Err(CustomRelaysError::Scheme { index: 0 });
const TOO_LONG: Result<&str, CustomRelaysError> = Err(CustomRelaysError::TooLong { index: 0 });

/// How single entries read: the canonical URL each becomes, or why it is
/// refused. The desktop's `relaySettingsModel.test.ts` runs the same table
/// against its own copy of the rules; change both together.
#[test]
fn custom_relay_urls_follow_the_shared_rules() {
    // Nine 60-character labels: a valid host whose URL is over 512 bytes.
    let too_long = format!("https://{}org", format!("{}.", "a".repeat(60)).repeat(9));
    let cases = [
        (
            "https://relay.example.org",
            Ok("https://relay.example.org/"),
        ),
        (
            "  https://relay.example.org/  ",
            Ok("https://relay.example.org/"),
        ),
        (
            "https://RELAY.Example.org:8443/",
            Ok("https://relay.example.org:8443/"),
        ),
        (
            "https://relay.example.org:443",
            Ok("https://relay.example.org/"),
        ),
        ("https://203.0.113.9", Ok("https://203.0.113.9/")),
        ("http://localhost:3340", Ok("http://localhost:3340/")),
        ("http://127.0.0.1:3340", Ok("http://127.0.0.1:3340/")),
        ("http://[::1]:3340", Ok("http://[::1]:3340/")),
        ("", INVALID),
        ("   ", INVALID),
        ("relay.example.org", INVALID),
        ("https://", INVALID),
        ("https://user:secret@relay.example.org", INVALID),
        ("https://relay.example.org/?token=1", INVALID),
        ("https://relay.example.org/#top", INVALID),
        ("https://relay.example.org/relay", INVALID),
        ("http://relay.example.org", SCHEME),
        ("http://192.0.2.7:3340", SCHEME),
        ("ftp://relay.example.org", SCHEME),
        ("wss://relay.example.org", SCHEME),
        (too_long.as_str(), TOO_LONG),
    ];
    for (entry, expected) in cases {
        let parsed = CustomRelays::parse(&[entry]).map(|relays| relays.urls()[0].to_string());
        assert_eq!(parsed, expected.map(str::to_owned), "{entry:?}");
    }
}

#[test]
fn custom_relay_lists_hold_one_to_three_distinct_urls() {
    let none: [&str; 0] = [];
    assert_eq!(CustomRelays::parse(&none), Err(CustomRelaysError::Empty));
    assert_eq!(
        CustomRelays::parse(&[
            "https://a.example.org",
            "https://b.example.org",
            "https://c.example.org",
            "https://d.example.org",
        ]),
        Err(CustomRelaysError::TooMany)
    );
    let three = CustomRelays::parse(&[
        "https://a.example.org",
        "https://b.example.org",
        "https://c.example.org",
    ])
    .unwrap();
    assert_eq!(three.urls().len(), 3);
    assert_eq!(three.urls()[2].as_str(), "https://c.example.org/");
    assert!(three.contains(&"https://b.example.org/".parse().unwrap()));
    assert_eq!(
        CustomRelays::parse(&["https://a.example.org", "https://A.example.org:443/"]),
        Err(CustomRelaysError::Duplicate { index: 1 })
    );
    assert_eq!(
        CustomRelays::parse(&["https://a.example.org", "http://relay.example.org"]),
        Err(CustomRelaysError::Scheme { index: 1 })
    );
    assert_eq!(CustomRelaysError::Duplicate { index: 1 }.index(), Some(1));
    assert_eq!(CustomRelaysError::TooMany.index(), None);
}

#[test]
fn the_default_relays_are_the_bundled_ones_only() {
    let map = default_relay_map();
    // The map keeps its relays sorted.
    let mut bundled: Vec<RelayUrl> = BUNDLED_RELAY_URLS
        .iter()
        .map(|url| url.parse().unwrap())
        .collect();
    bundled.sort();
    assert_eq!(map.urls::<Vec<_>>(), bundled);
    for url in RelayMode::Default.relay_map().urls::<Vec<_>>() {
        assert!(!map.contains(&url), "n0's {url} is not a default relay");
    }
    assert_eq!(
        RelayChoice::Default.relay_mode(),
        Some(RelayMode::Custom(default_relay_map()))
    );
}

#[test]
fn the_bundled_pkarr_relays_parse_without_a_trailing_slash() {
    let relays = bundled_pkarr_relays();
    assert_eq!(relays.len(), BUNDLED_PKARR_RELAY_URLS.len());
    for (url, bundled) in relays.iter().zip(BUNDLED_PKARR_RELAY_URLS) {
        assert_eq!(url.as_str(), *bundled);
        // iroh's client appends the record key as one more path segment, so
        // a trailing slash would leave an empty one.
        assert!(!url.path().ends_with('/'), "{url}");
        assert_eq!(url.scheme(), "https", "{url}");
    }
}

#[test]
fn a_custom_choice_takes_only_the_users_relays() {
    assert_eq!(RelayChoice::default(), RelayChoice::Default);
    let custom = CustomRelays::parse(&["https://relay.example.org"]).unwrap();
    assert_eq!(
        RelayChoice::Custom(custom.clone()).relay_mode(),
        Some(RelayMode::custom(custom.urls().iter().cloned()))
    );
    assert_eq!(
        custom.relay_map(),
        RelayMode::custom(custom.urls().iter().cloned()).relay_map()
    );
    assert!(!default_relay_map().is_empty());
}

#[test]
fn every_published_change_takes_the_next_seq() {
    let publisher = RelayStatusPublisher::default();
    let mut statuses = publisher.subscribe();
    let custom = RelayChoice::Custom(CustomRelays::parse(&["https://relay.example.org"]).unwrap());
    let update = |seq, choice: &RelayChoice, status| RelayStatusUpdate {
        seq,
        choice: choice.clone(),
        status,
        last_resort: false,
    };
    let none = RelayChoice::Default;
    assert_eq!(
        *statuses.borrow_and_update(),
        update(0, &none, RelayRouteStatus::Off)
    );
    assert!(!publisher.publish(&none, RelayRouteStatus::Off));
    assert!(!statuses.has_changed().unwrap());
    assert!(publisher.publish(&custom, RelayRouteStatus::CustomConnecting));
    assert!(statuses.has_changed().unwrap());
    assert_eq!(
        *statuses.borrow_and_update(),
        update(1, &custom, RelayRouteStatus::CustomConnecting)
    );
    assert!(
        !publisher
            .clone()
            .publish(&custom, RelayRouteStatus::CustomConnecting)
    );
    assert!(!statuses.has_changed().unwrap());
    // The same status from a runtime on other relays is a change.
    assert!(publisher.publish(&none, RelayRouteStatus::CustomConnecting));
    assert!(publisher.publish(&none, RelayRouteStatus::Off));
    assert_eq!(publisher.current(), update(3, &none, RelayRouteStatus::Off));
}

#[tokio::test]
async fn a_probe_answers_from_a_live_relay() {
    let (_map, url, server) = run_relay_server().await.expect("start a local test relay");
    let connect_time = tokio::time::timeout(
        Duration::from_secs(30),
        probe_relay_with(url, Duration::from_secs(20), RelayTls::insecure_for_tests()),
    )
    .await
    .expect("the probe finished within its own timeout")
    .expect("the live test relay answered the probe");
    assert!(connect_time < Duration::from_secs(20));
    server.shutdown().await.expect("stop the test relay");
}

#[tokio::test]
async fn a_probe_of_a_closed_port_is_unreachable() {
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let url = format!("https://127.0.0.1:{port}").parse().unwrap();
    let probed = tokio::time::timeout(
        Duration::from_secs(20),
        probe_relay_with(url, Duration::from_secs(2), RelayTls::insecure_for_tests()),
    )
    .await
    .expect("the probe gave up within its own timeout");
    assert!(
        matches!(probed, Err(RelayProbeError::Unreachable { .. })),
        "{probed:?}"
    );
}

/// The attended endpoints' choice: the custom relays first, then the default
/// ones that are not among them, the pkarr relay kept; the default choice as
/// it is.
#[test]
fn attended_endpoints_add_the_default_relays_to_custom_ones() {
    let pkarr: Url = "https://relay.example.org:8443/pkarr".parse().unwrap();
    let custom = CustomRelays::parse(&["https://relay.example.org", BUNDLED_RELAY_URLS[0]])
        .unwrap()
        .with_pkarr(Some(pkarr.clone()));
    let RelayChoice::Custom(attended) = RelayChoice::Custom(custom.clone()).with_default_relays()
    else {
        panic!("custom relays stay custom");
    };
    let mut expected = custom.urls().to_vec();
    for url in default_relay_map().urls::<Vec<RelayUrl>>() {
        if !expected.contains(&url) {
            expected.push(url);
        }
    }
    assert_eq!(attended.urls(), expected.as_slice());
    assert_eq!(&attended.urls()[..2], custom.urls());
    assert_eq!(attended.pkarr(), Some(&pkarr));
    assert_eq!(
        RelayChoice::Default.with_default_relays(),
        RelayChoice::Default
    );
    assert_eq!(RelayChoice::Default.pkarr(), None);
}

#[test]
fn space_relays_are_bounded_ordered_and_secondary_to_the_stored_choice() {
    let custom = CustomRelays::parse(&["https://own.example/"])
        .unwrap()
        .with_pkarr(Some("https://own.example/pkarr".parse().unwrap()));
    let stored = RelayChoice::Custom(custom.clone());
    let pins = std::iter::once(custom.urls()[0].clone()).chain((0..10).flat_map(|n| {
        let url: RelayUrl = format!("https://space-{n}.example/").parse().unwrap();
        [url.clone(), url]
    }));
    let choice = stored.with_space_relays(pins);
    assert_eq!(choice.configured(), stored);
    assert_eq!(choice.space_urls().len(), MAX_SPACE_RELAYS);
    assert_eq!(choice.space_urls()[0].as_str(), "https://space-0.example/");
    assert_eq!(choice.space_urls()[5].as_str(), "https://space-5.example/");
    assert_eq!(choice.preferred_urls()[0], custom.urls()[0]);
    assert_eq!(choice.primary().unwrap(), custom);
    assert_eq!(choice.pkarr(), stored.pkarr());
    assert_eq!(choice.with_space_relays([]), stored);
    let space_only = RelayChoice::Default.with_space_relays(choice.space_urls().to_vec());
    assert_eq!(space_only.configured(), RelayChoice::Default);
    let mut tiers = default_relay_map().urls::<Vec<RelayUrl>>();
    for url in choice.space_urls() {
        if !tiers.contains(url) {
            tiers.push(url.clone());
        }
    }
    assert_eq!(
        space_only.primary().unwrap().urls(),
        tiers,
        "a trusted Space relay adds a tier and never replaces the bundled relays"
    );
    assert_eq!(
        space_only.with_space_relays(choice.space_urls().to_vec()),
        space_only
    );
}

/// The per-relay read is a cached pass: a relay the choice does not name is address only,
/// and asking about another relay never dials it. A chosen relay reads connected with its
/// home, connecting while it has not connected, and unreachable once a monitor says so.
#[tokio::test]
async fn reading_relays_never_dials_and_tells_trusted_from_not() {
    let (_map_a, relay_a, server_a) = run_relay_server().await.expect("start relay A");
    let (_map_b, relay_b, server_b) = run_relay_server().await.expect("start relay B");
    crate::EndpointConfig::with_local_test_network(None, async {
        let choice_a = RelayChoice::Custom(CustomRelays::parse(&[relay_a.as_str()]).unwrap());
        let endpoint = crate::EndpointConfig::new(
            SecretKey::from_bytes(&[0x4a; 32]),
            crate::EndpointMode::RelayOnly,
        )
        .relays(choice_a.clone())
        .insecure_test_relays()
        .test_pkarr_relays(Vec::new())
        .bind()
        .await
        .expect("bind the endpoint on relay A");
        tokio::time::timeout(Duration::from_secs(20), endpoint.online())
            .await
            .expect("relay A connects");
        let relays = [relay_a.clone(), relay_b.clone()];

        let readings = read_relay_states(&endpoint, &choice_a, &relays);
        assert_eq!(readings[0].state, Some(RelayConnection::Connected));
        assert_eq!(readings[0].latency, None);
        assert_eq!(readings[1].state, None, "relay B is address only");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            server_b.metrics().server.accepts.get(),
            0,
            "the read never dialed relay B"
        );

        let both = RelayChoice::Custom(
            CustomRelays::parse(&[relay_a.as_str(), relay_b.as_str()]).unwrap(),
        );
        let readings = read_relay_states(&endpoint, &both, &relays);
        assert_eq!(readings[1].state, Some(RelayConnection::Connecting));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            server_b.metrics().server.accepts.get(),
            0,
            "a trusted relay it never reached is still not dialed"
        );

        unreachable::set_unreachable(
            endpoint.id(),
            unreachable::DeadBy::Liveness,
            [relay_b.clone()],
        );
        let readings = read_relay_states(&endpoint, &both, &relays);
        assert_eq!(readings[1].state, Some(RelayConnection::Unreachable));
        unreachable::clear_unreachable(endpoint.id(), unreachable::DeadBy::Liveness);
        endpoint.close().await;
    })
    .await;
    server_a.shutdown().await.expect("stop relay A");
    server_b.shutdown().await.expect("stop relay B");
}

/// R7-4: n0's relays are told by host, for every host iroh's n0 maps name, however a URL
/// writes it: with or without the trailing dot, in any case, with a port or a path. A
/// lookalike host, another relay and an IP literal are not n0's.
#[test]
fn n0s_relays_are_told_by_host() {
    let n0 = n0_relay_map()
        .urls::<Vec<RelayUrl>>()
        .into_iter()
        .chain(iroh::defaults::staging::default_relay_map().urls::<Vec<_>>());
    for relay in n0 {
        let host = relay.host_str().unwrap();
        let bare = host.trim_end_matches('.');
        for text in [
            relay.to_string(),
            format!("https://{bare}"),
            format!("https://{}", bare.to_uppercase()),
            format!("https://{host}:8443/relay"),
            format!("http://{bare}/path?query"),
        ] {
            assert!(is_n0_relay(&text.parse().unwrap()), "{text}");
        }
        let lookalike = format!("https://{bare}.example.org");
        assert!(!is_n0_relay(&lookalike.parse().unwrap()), "{lookalike}");
    }
    for text in [
        "https://relay.example.org",
        "https://203.0.113.7",
        "https://[2001:db8::1]",
    ] {
        assert!(!is_n0_relay(&text.parse().unwrap()), "{text}");
    }
}
