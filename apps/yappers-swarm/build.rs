//! Embeds the bot's Windows manifest, which opts `yappers-bot` into the segment heap
//! (Windows 10 2004+): the NT/LFH process heap kept far more committed than allocated
//! under a bloat run. The same `heapType` as the desktop app's manifest.

use std::{env, path::PathBuf};

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest dir"))
        .join("windows-app-manifest.xml");
    println!("cargo:rerun-if-changed={}", manifest.display());
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo:rustc-link-arg-bin=yappers-bot=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=yappers-bot=/MANIFESTINPUT:{}",
            manifest.display()
        );
    }
}
