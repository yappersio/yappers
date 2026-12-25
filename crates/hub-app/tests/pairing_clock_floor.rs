//! A system clock that reads below the time floor (set back a little by a time sync, or simply
//! wrong) must not stop a new device from showing its pairing code. In a file of its own: the
//! floor belongs to the whole process.

use std::sync::Arc;

use hub_app::{HubApp, PendingDevicePairing};
use hub_net::{EndpointMode, RelayChoice};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pairing_starts_while_the_system_clock_is_below_the_time_floor() {
    let now = hub_core::time::unix_now_ms().unwrap();
    hub_core::time::time_floor().raise(now + 60_000);
    assert!(hub_core::time::raw_clock_behind_floor_ms().is_some());

    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let pending = PendingDevicePairing::start(app, EndpointMode::LocalOnly, &RelayChoice::Default)
        .await
        .expect("a clock behind the floor starts a pairing");
    let code = pending.pairing_code().expect("a new device shows a code");
    assert!(hub_core::pairing_code::decode_pairing_qr(code).is_ok());
}
