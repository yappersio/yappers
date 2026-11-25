//! Refuses hub-store's test-support feature in an unmarked release build.
#[path = "src/build_guard.rs"]
mod build_guard;

fn main() {
    let test_support = std::env::var_os("CARGO_FEATURE_TEST_SUPPORT").is_some();
    for name in [
        "CARGO_FEATURE_TEST_SUPPORT",
        "HUB_STORE_TEST_SUPPORT",
        "PROFILE",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    println!("cargo:rustc-check-cfg=cfg(hub_store_harness_release)");

    let marker = std::env::var("HUB_STORE_TEST_SUPPORT").ok();
    let profile = std::env::var("PROFILE").unwrap_or_default();
    if let Err(message) = build_guard::guard(test_support, marker.as_deref(), &profile) {
        println!("cargo:warning={message}");
        println!("cargo:rustc-cfg=hub_store_harness_release");
    }
}
