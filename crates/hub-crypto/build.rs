fn main() {
    println!("cargo:rerun-if-changed=src/vault/user_presence.m");
    if matches!(
        std::env::var("CARGO_CFG_TARGET_OS").as_deref(),
        Ok("macos" | "ios")
    ) {
        cc::Build::new()
            .file("src/vault/user_presence.m")
            .flag("-fobjc-arc")
            .compile("hub_recovery_user_presence");
        println!("cargo:rustc-link-lib=framework=LocalAuthentication");
        println!("cargo:rustc-link-lib=framework=Foundation");
    }
}
