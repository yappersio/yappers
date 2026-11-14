//! H-3: what a suspended app does on the way to the background leaves the store usable.
#![deny(missing_docs, warnings)]
#![allow(clippy::unwrap_used)]

use hub_app::HubApp;

#[test]
fn prepare_for_background_leaves_the_store_usable() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    app.prepare_for_background();
    app.prepare_for_background();
    assert_eq!(
        app.store().schema_version().unwrap(),
        hub_store::Store::supported_schema_version()
    );
}
