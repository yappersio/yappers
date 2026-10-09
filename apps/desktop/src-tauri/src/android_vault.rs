//! Private native boundary: DEKs travel Rust <-> JNI, never through a WebView handler.
use std::sync::Arc;

use data_encoding::BASE64;
use hub_crypto::vault::{
    AndroidDekStore, AndroidWrappedDek, VaultError, android_keystore_alias,
    install_android_dek_store,
};
use serde::{Deserialize, Serialize};
use tauri::{
    Runtime,
    plugin::{Builder, PluginHandle, TauriPlugin},
};
use zeroize::{Zeroize, Zeroizing};

struct NativeDekStore<R: Runtime>(PluginHandle<R>);

#[derive(Serialize)]
struct WrapRequest<'a> {
    alias: String,
    aad: String,
    dek: &'a str,
}
#[derive(Serialize)]
struct UnwrapRequest {
    alias: String,
    aad: String,
    nonce: String,
    ciphertext: String,
}
#[derive(Serialize)]
struct AliasRequest {
    alias: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WrapResponse {
    nonce: String,
    ciphertext: String,
    strong_box: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DekResponse {
    dek: String,
}
impl Drop for DekResponse {
    fn drop(&mut self) {
        self.dek.zeroize();
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyResponse {}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PresenceResponse {
    present: bool,
}

fn fixed_bytes<const N: usize>(encoded: &str) -> Result<[u8; N], VaultError> {
    if encoded.len() != N.div_ceil(3) * 4 {
        return Err(VaultError::ProtectionFailed);
    }
    let decoded = Zeroizing::new(
        BASE64
            .decode(encoded.as_bytes())
            .map_err(|_| VaultError::ProtectionFailed)?,
    );
    decoded
        .as_slice()
        .try_into()
        .map_err(|_| VaultError::ProtectionFailed)
}

impl<R: Runtime> AndroidDekStore for NativeDekStore<R> {
    fn requires_blocking(&self) -> bool {
        true
    }
    fn wrap(
        &self,
        locator: [u8; 32],
        dek: &[u8; 32],
        aad: &[u8],
    ) -> Result<AndroidWrappedDek, VaultError> {
        if aad.is_empty() || aad.len() > 256 {
            return Err(VaultError::InvalidRecord);
        }
        let encoded_dek = Zeroizing::new(BASE64.encode(dek));
        let response: WrapResponse = self
            .0
            .run_mobile_plugin(
                "wrap",
                WrapRequest {
                    alias: android_keystore_alias(locator),
                    aad: BASE64.encode(aad),
                    dek: &encoded_dek,
                },
            )
            .map_err(|_| VaultError::ProtectionFailed)?;
        // Hardware is not promised on every device. Native creation chooses StrongBox if available.
        let _strong_box = response.strong_box;
        Ok(AndroidWrappedDek {
            nonce: fixed_bytes(&response.nonce)?,
            ciphertext: fixed_bytes(&response.ciphertext)?,
        })
    }

    fn unwrap(
        &self,
        locator: [u8; 32],
        wrapped: &AndroidWrappedDek,
        aad: &[u8],
    ) -> Result<Zeroizing<[u8; 32]>, VaultError> {
        if aad.is_empty() || aad.len() > 256 {
            return Err(VaultError::InvalidRecord);
        }
        let response: DekResponse = self
            .0
            .run_mobile_plugin(
                "unwrap",
                UnwrapRequest {
                    alias: android_keystore_alias(locator),
                    aad: BASE64.encode(aad),
                    nonce: BASE64.encode(&wrapped.nonce),
                    ciphertext: BASE64.encode(&wrapped.ciphertext),
                },
            )
            .map_err(|_| VaultError::UnlockFailed)?;
        fixed_bytes(&response.dek).map(Zeroizing::new)
    }

    fn delete(&self, locator: [u8; 32]) -> Result<(), VaultError> {
        let _: EmptyResponse = self
            .0
            .run_mobile_plugin(
                "remove",
                AliasRequest {
                    alias: android_keystore_alias(locator),
                },
            )
            .map_err(|_| VaultError::ProtectionFailed)?;
        Ok(())
    }

    fn contains(&self, locator: [u8; 32]) -> Result<bool, VaultError> {
        let response: PresenceResponse = self
            .0
            .run_mobile_plugin(
                "contains",
                AliasRequest {
                    alias: android_keystore_alias(locator),
                },
            )
            .map_err(|_| VaultError::ProtectorUnavailable)?;
        Ok(response.present)
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("android-vault")
        .setup(|_, api| {
            let native = api.register_android_plugin("io.yappers.app", "AndroidVaultPlugin")?;
            install_android_dek_store(Arc::new(NativeDekStore(native)))?;
            Ok(())
        })
        // Intentionally no invoke_handler, JS initialization script, or capability permission.
        .build()
}
