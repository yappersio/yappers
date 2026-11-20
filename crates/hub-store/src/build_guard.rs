//! The build guard for hub-store's harness-only features. `build.rs` includes
//! this file to refuse an unmarked product build; the tests below run with the
//! library's tests.

/// A harness build is marked only by the exact value `1`; `0` or any other
/// text is not a marker.
pub(crate) fn marked(value: Option<&str>) -> bool {
    value == Some("1")
}

/// Refuses the harness features unless this is a marked harness build. A
/// dependent test build may enable `test-support` in a debug profile; it is a
/// defect in a release build, and `updater-gate-fixture` needs the marker in
/// every profile.
pub(crate) fn guard(
    updater_gate_fixture: bool,
    test_support: bool,
    marker: Option<&str>,
    profile: &str,
    _primary: bool,
) -> Result<(), &'static str> {
    let feature = if updater_gate_fixture {
        "updater-gate-fixture"
    } else if test_support {
        "test-support"
    } else {
        return Ok(());
    };
    let marked = marked(marker);
    if marked {
        return Ok(());
    }
    if feature == "test-support" {
        // Dependent unit tests enable this only for hub-store's test oracles.
        // It is a product-build defect only in a release build, where the
        // data-directory guard would panic on the platform default path.
        return if profile == "release" {
            Err("hub-store's test-support feature cannot be enabled in a release build")
        } else {
            Ok(())
        };
    }
    if profile == "release" {
        return Err(
            "hub-store's updater-gate-fixture feature cannot be enabled in a release build",
        );
    }
    Err("hub-store's updater-gate-fixture feature requires HUB_UPDATER_GATE_FIXTURE=1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_value_one_is_a_marker() {
        assert!(marked(Some("1")));
        assert!(!marked(Some("0")));
        assert!(!marked(Some("true")));
        assert!(!marked(None));
    }

    #[test]
    fn a_product_build_without_the_features_passes() {
        assert_eq!(guard(false, false, None, "release", false), Ok(()));
    }

    #[test]
    fn an_unmarked_dependency_fixture_build_is_refused() {
        assert_eq!(
            guard(true, false, None, "debug", false),
            Err("hub-store's updater-gate-fixture feature requires HUB_UPDATER_GATE_FIXTURE=1")
        );
        assert_eq!(
            guard(true, false, Some("0"), "debug", false),
            Err("hub-store's updater-gate-fixture feature requires HUB_UPDATER_GATE_FIXTURE=1")
        );
        assert_eq!(guard(false, true, None, "debug", false), Ok(()));
    }

    #[test]
    fn an_unmarked_release_build_is_refused_even_when_primary() {
        assert_eq!(
            guard(false, true, None, "release", true),
            Err("hub-store's test-support feature cannot be enabled in a release build")
        );
        assert_eq!(
            guard(true, false, None, "release", true),
            Err("hub-store's updater-gate-fixture feature cannot be enabled in a release build")
        );
    }

    #[test]
    fn the_store_own_test_build_may_enable_test_support() {
        assert_eq!(guard(false, true, None, "debug", true), Ok(()));
        assert_eq!(guard(false, true, Some("1"), "debug", false), Ok(()));
        assert_eq!(guard(true, false, Some("1"), "debug", false), Ok(()));
    }
}
