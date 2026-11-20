//! Refuses hub-store's harness-only features in an unmarked build.
#[path = "src/build_guard.rs"]
mod build_guard;

fn main() {
    let fixture = std::env::var_os("CARGO_FEATURE_UPDATER_GATE_FIXTURE").is_some();
    let test_support = std::env::var_os("CARGO_FEATURE_TEST_SUPPORT").is_some();
    for name in [
        "CARGO_FEATURE_TEST_SUPPORT",
        "CARGO_FEATURE_UPDATER_GATE_FIXTURE",
        "HUB_UPDATER_GATE_FIXTURE",
        "PROFILE",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    println!("cargo:rustc-check-cfg=cfg(hub_store_harness_unmarked)");
    println!("cargo:rustc-check-cfg=cfg(hub_store_harness_release)");

    let marker = std::env::var("HUB_UPDATER_GATE_FIXTURE").ok();
    let profile = std::env::var("PROFILE").unwrap_or_default();
    let primary = std::env::var_os("CARGO_PRIMARY_PACKAGE").is_some();
    if let Err(message) =
        build_guard::guard(fixture, test_support, marker.as_deref(), &profile, primary)
    {
        println!("cargo:warning={message}");
        if message.contains("release build") {
            println!("cargo:rustc-cfg=hub_store_harness_release");
        } else {
            println!("cargo:rustc-cfg=hub_store_harness_unmarked");
        }
    }
}
