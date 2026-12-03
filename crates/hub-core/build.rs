//! CLK-A20: the time this crate was built, as a floor no reading of the system clock goes
//! below (`time::BUILD_FLOOR_MS`). `SOURCE_DATE_EPOCH` (seconds) wins when set, so a
//! reproducible build bakes the same floor; otherwise the build machine's clock.

use std::time::{SystemTime, UNIX_EPOCH};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    let floor_ms = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|seconds| seconds.trim().parse::<u64>().ok())
        .map(|seconds| seconds.saturating_mul(1_000))
        .unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(0))
        });
    println!("cargo:rustc-env=HUB_BUILD_FLOOR_MS={floor_ms}");
}
