//! The build guard for hub-store's test-support feature. `build.rs` includes
//! this file to refuse the feature in an unmarked release build; the tests
//! below run with the library's tests.

/// A harness build is marked only by the exact value `1`; `0` or any other
/// text is not a marker.
pub(crate) fn marked(value: Option<&str>) -> bool {
    value == Some("1")
}

/// Refuses `test-support` in a release build unless this is a marked harness
/// build. A dependent test build may enable it in debug.
pub(crate) fn guard(
    test_support: bool,
    marker: Option<&str>,
    profile: &str,
) -> Result<(), &'static str> {
    if !test_support || profile != "release" || marked(marker) {
        return Ok(());
    }
    Err("hub-store's test-support feature requires HUB_STORE_TEST_SUPPORT=1 in a release build")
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
    fn a_product_build_without_the_feature_passes() {
        assert_eq!(guard(false, None, "release"), Ok(()));
    }

    #[test]
    fn a_debug_test_build_may_enable_test_support() {
        assert_eq!(guard(true, None, "debug"), Ok(()));
    }

    #[test]
    fn a_marked_release_build_may_enable_test_support() {
        assert_eq!(guard(true, Some("1"), "release"), Ok(()));
    }

    #[test]
    fn an_unmarked_release_build_is_refused() {
        assert_eq!(
            guard(true, None, "release"),
            Err(
                "hub-store's test-support feature requires HUB_STORE_TEST_SUPPORT=1 in a release build"
            )
        );
        assert_eq!(
            guard(true, Some("0"), "release"),
            Err(
                "hub-store's test-support feature requires HUB_STORE_TEST_SUPPORT=1 in a release build"
            )
        );
    }
}
