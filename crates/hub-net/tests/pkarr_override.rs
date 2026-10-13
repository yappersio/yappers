//! The pkarr relays every public endpoint and short-code registry uses
//! (`hub_net::relays::bundled_pkarr_relays`): only a build with the
//! test-only `swarm-hooks` feature lets the bot swarm put its own in their
//! place. One test per build, in a process of its own, since it sets the
//! process's environment.

use hub_net::relays::{BUNDLED_PKARR_RELAY_URLS, bundled_pkarr_relays};

/// What the bot swarm sets for a bot's process.
const SWARM_PKARR_RELAYS_ENV: &str = "HUB_SWARM_PKARR_RELAYS";

fn bundled() -> Vec<String> {
    BUNDLED_PKARR_RELAY_URLS
        .iter()
        .map(|url| (*url).to_owned())
        .collect()
}

fn current() -> Vec<String> {
    bundled_pkarr_relays()
        .iter()
        .map(|url| url.as_str().to_owned())
        .collect()
}

/// Without the feature nothing reads the swarm's variable: the bundled
/// relays stay whatever it says.
#[cfg(not(feature = "swarm-hooks"))]
#[test]
fn a_product_build_keeps_the_bundled_pkarr_relays() {
    // SAFETY: the only test in this binary; no other thread reads the
    // environment meanwhile.
    unsafe { std::env::set_var(SWARM_PKARR_RELAYS_ENV, "http://127.0.0.1:9/pkarr") };
    assert_eq!(current(), bundled());
}

/// With the feature the swarm's variable, then its setter, take the
/// bundled relays' place.
#[cfg(feature = "swarm-hooks")]
#[test]
fn a_swarm_build_takes_the_runs_pkarr_relays() {
    assert_eq!(
        hub_net::swarm_hooks::PKARR_RELAYS_ENV,
        SWARM_PKARR_RELAYS_ENV
    );
    assert_eq!(current(), bundled());
    // SAFETY: the only test in this binary; no other thread reads the
    // environment meanwhile.
    unsafe {
        std::env::set_var(
            SWARM_PKARR_RELAYS_ENV,
            "http://127.0.0.1:9/pkarr, http://127.0.0.1:10/pkarr",
        );
    };
    assert_eq!(
        current(),
        ["http://127.0.0.1:9/pkarr", "http://127.0.0.1:10/pkarr"]
    );
    hub_net::swarm_hooks::set_pkarr_relays(vec!["http://127.0.0.1:11/pkarr".parse().unwrap()]);
    assert_eq!(current(), ["http://127.0.0.1:11/pkarr"]);
}
