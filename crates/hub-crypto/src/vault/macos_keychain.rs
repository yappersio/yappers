use zeroize::Zeroizing;

use super::VaultError;

const SERVICE: &str = "computer.iroh.hub.vault-dek.v1";

pub(super) trait MacOsDekStore: Send + Sync {
    async fn store(&self, locator: [u8; 16], dek: &[u8; 32]) -> Result<(), VaultError>;
    async fn load(&self, locator: [u8; 16]) -> Result<Zeroizing<[u8; 32]>, VaultError>;
    async fn delete(&self, locator: [u8; 16]) -> Result<(), VaultError>;
}

#[cfg(target_os = "macos")]
pub(super) struct SystemMacOsDekStore;

#[cfg(target_os = "macos")]
impl MacOsDekStore for SystemMacOsDekStore {
    async fn store(&self, locator: [u8; 16], dek: &[u8; 32]) -> Result<(), VaultError> {
        let account = locator_hex(locator);
        let dek = Zeroizing::new(*dek);
        tokio::task::spawn_blocking(move || {
            security_framework::passwords::set_generic_password(SERVICE, &account, &dek)
                .map_err(|_| VaultError::ProtectorUnavailable)
        })
        .await
        .map_err(|_| VaultError::ProtectorUnavailable)?
    }

    async fn load(&self, locator: [u8; 16]) -> Result<Zeroizing<[u8; 32]>, VaultError> {
        let account = locator_hex(locator);
        let dek = tokio::task::spawn_blocking(move || {
            security_framework::passwords::get_generic_password(SERVICE, &account)
                .map(Zeroizing::new)
                .map_err(|_| VaultError::ProtectorUnavailable)
        })
        .await
        .map_err(|_| VaultError::ProtectorUnavailable)??;
        let bytes: [u8; 32] = dek
            .as_slice()
            .try_into()
            .map_err(|_| VaultError::UnlockFailed)?;
        Ok(Zeroizing::new(bytes))
    }

    async fn delete(&self, locator: [u8; 16]) -> Result<(), VaultError> {
        let account = locator_hex(locator);
        tokio::task::spawn_blocking(move || {
            security_framework::passwords::delete_generic_password(SERVICE, &account)
                .map_err(|_| VaultError::ProtectorUnavailable)
        })
        .await
        .map_err(|_| VaultError::ProtectorUnavailable)?
    }
}

#[cfg(target_os = "macos")]
fn locator_hex(locator: [u8; 16]) -> String {
    data_encoding::HEXLOWER.encode(&locator)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_name_is_fixed_and_metadata_free() {
        assert_eq!(SERVICE, "computer.iroh.hub.vault-dek.v1");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn locator_is_canonical_lowercase_hex() {
        assert_eq!(locator_hex([0xab; 16]), "abababababababababababababababab");
    }
}
