//! The build guard for harness-only features (runtime-e2e, swarm-hooks and
//! updater-gate-fixture, whose store feature also requires a marker): none may
//! reach a signed, unmarked desktop build. `build.rs` includes this file; the
//! unit tests below run with the library's tests.

/// Environment keys that name a signing identity or certificate.
pub(crate) const RUNTIME_SIGNING_ENV: &[&str] = &[
    "TAURI_SIGNING_PRIVATE_KEY",
    "TAURI_SIGNING_PRIVATE_KEY_PASSWORD",
    "APPLE_SIGNING_IDENTITY",
    "APPLE_CERTIFICATE",
    "APPLE_CERTIFICATE_PASSWORD",
    "WINDOWS_CERTIFICATE",
    "WINDOWS_CERTIFICATE_THUMBPRINT",
    "WINDOWS_CERTIFICATE_PASSWORD",
    "CSC_LINK",
    "CSC_KEY_PASSWORD",
];

/// A cargo feature only a harness build turns on, and the marker that build
/// must set.
pub(crate) struct HarnessFeature {
    /// The feature's name in messages and the provenance list.
    pub(crate) name: &'static str,
    /// The `CARGO_FEATURE_*` environment key cargo sets for it.
    pub(crate) cargo_feature: &'static str,
    /// The environment key that marks the build as a harness build.
    pub(crate) marker: &'static str,
}

pub(crate) const RUNTIME_E2E: HarnessFeature = HarnessFeature {
    name: "runtime-e2e",
    cargo_feature: "CARGO_FEATURE_RUNTIME_E2E",
    marker: "HUB_RUNTIME_E2E_BUILD",
};

pub(crate) const SWARM_HOOKS: HarnessFeature = HarnessFeature {
    name: "swarm-hooks",
    cargo_feature: "CARGO_FEATURE_SWARM_HOOKS",
    marker: "HUB_SWARM_HOOKS_BUILD",
};

pub(crate) const UPDATER_GATE_FIXTURE: HarnessFeature = HarnessFeature {
    name: "updater-gate-fixture",
    cargo_feature: "CARGO_FEATURE_UPDATER_GATE_FIXTURE",
    marker: "HUB_UPDATER_GATE_FIXTURE",
};

/// Refuses `feature` unless it is a marked harness build with no signing
/// environment key set; a build without it is a product build and passes.
pub(crate) fn guard(feature: &HarnessFeature, is_set: impl Fn(&str) -> bool) -> Result<(), String> {
    if !is_set(feature.cargo_feature) {
        return Ok(());
    }
    if let Some(key) = RUNTIME_SIGNING_ENV.iter().find(|key| is_set(key)) {
        return Err(format!(
            "{} refuses signing environment keys ({key} is set)",
            feature.name
        ));
    }
    if !is_set(feature.marker) {
        return Err(format!(
            "{} requires {}=1 for a harness build",
            feature.name, feature.marker
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard_with(feature: &HarnessFeature, set: &[&str]) -> Result<(), String> {
        guard(feature, |key| set.contains(&key))
    }

    #[test]
    fn a_product_build_passes_even_when_signed() {
        assert_eq!(
            guard_with(&RUNTIME_E2E, &["TAURI_SIGNING_PRIVATE_KEY"]),
            Ok(())
        );
        assert_eq!(guard_with(&SWARM_HOOKS, &["WINDOWS_CERTIFICATE"]), Ok(()));
    }

    #[test]
    fn a_harness_feature_without_its_marker_names_the_marker() {
        assert_eq!(
            guard_with(&RUNTIME_E2E, &["CARGO_FEATURE_RUNTIME_E2E"]),
            Err("runtime-e2e requires HUB_RUNTIME_E2E_BUILD=1 for a harness build".to_owned())
        );
        assert_eq!(
            guard_with(&SWARM_HOOKS, &["CARGO_FEATURE_SWARM_HOOKS"]),
            Err("swarm-hooks requires HUB_SWARM_HOOKS_BUILD=1 for a harness build".to_owned())
        );
    }

    #[test]
    fn a_marked_harness_feature_refuses_signing_keys() {
        assert_eq!(
            guard_with(
                &RUNTIME_E2E,
                &[
                    "CARGO_FEATURE_RUNTIME_E2E",
                    "HUB_RUNTIME_E2E_BUILD",
                    "CSC_LINK"
                ],
            ),
            Err("runtime-e2e refuses signing environment keys (CSC_LINK is set)".to_owned())
        );
        assert_eq!(
            guard_with(
                &SWARM_HOOKS,
                &[
                    "CARGO_FEATURE_SWARM_HOOKS",
                    "HUB_SWARM_HOOKS_BUILD",
                    "APPLE_CERTIFICATE"
                ],
            ),
            Err(
                "swarm-hooks refuses signing environment keys (APPLE_CERTIFICATE is set)"
                    .to_owned()
            )
        );
    }

    #[test]
    fn the_release_gate_fixture_needs_its_marker() {
        assert_eq!(
            guard_with(
                &UPDATER_GATE_FIXTURE,
                &["CARGO_FEATURE_UPDATER_GATE_FIXTURE"]
            ),
            Err(
                "updater-gate-fixture requires HUB_UPDATER_GATE_FIXTURE=1 for a harness build"
                    .to_owned()
            )
        );
        assert_eq!(
            guard_with(
                &UPDATER_GATE_FIXTURE,
                &[
                    "CARGO_FEATURE_UPDATER_GATE_FIXTURE",
                    "HUB_UPDATER_GATE_FIXTURE"
                ],
            ),
            Ok(())
        );
    }

    #[test]
    fn a_marked_harness_feature_with_no_signing_key_passes() {
        assert_eq!(
            guard_with(
                &RUNTIME_E2E,
                &["CARGO_FEATURE_RUNTIME_E2E", "HUB_RUNTIME_E2E_BUILD"],
            ),
            Ok(())
        );
        assert_eq!(
            guard_with(
                &SWARM_HOOKS,
                &["CARGO_FEATURE_SWARM_HOOKS", "HUB_SWARM_HOOKS_BUILD"],
            ),
            Ok(())
        );
    }
}
