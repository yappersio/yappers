use zeroize::Zeroizing;

use super::VaultError;

const SERVICE: &str = "computer.iroh.hub.vault-dek.v1";
const ERR_SEC_DUPLICATE_ITEM: i32 = -25299;
// Security.framework errSecItemNotFound (security-framework-sys 2.17.0 base.rs).
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

fn map_delete_generic_password_error(status: i32) -> Result<(), VaultError> {
    if status == ERR_SEC_ITEM_NOT_FOUND {
        Ok(())
    } else {
        Err(VaultError::ProtectorUnavailable)
    }
}

fn map_add_generic_password_error(status: i32) -> VaultError {
    if status == ERR_SEC_DUPLICATE_ITEM {
        VaultError::ProtectionFailed
    } else {
        VaultError::ProtectorUnavailable
    }
}

pub(super) trait MacOsDekStore: Send + Sync {
    async fn store(&self, locator: [u8; 16], dek: &[u8; 32]) -> Result<(), VaultError>;
    async fn load(&self, locator: [u8; 16]) -> Result<Zeroizing<[u8; 32]>, VaultError>;
    async fn load_optional(
        &self,
        locator: [u8; 16],
    ) -> Result<Option<Zeroizing<[u8; 32]>>, VaultError>;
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
            let keychain = security_framework::os::macos::keychain::SecKeychain::default()
                .map_err(|_| VaultError::ProtectorUnavailable)?;
            keychain
                .add_generic_password(SERVICE, &account, dek.as_slice())
                .map_err(|error| map_add_generic_password_error(error.code()))
        })
        .await
        .map_err(|_| VaultError::ProtectorUnavailable)?
    }

    async fn load(&self, locator: [u8; 16]) -> Result<Zeroizing<[u8; 32]>, VaultError> {
        self.load_optional(locator)
            .await?
            .ok_or(VaultError::ProtectorUnavailable)
    }

    async fn load_optional(
        &self,
        locator: [u8; 16],
    ) -> Result<Option<Zeroizing<[u8; 32]>>, VaultError> {
        let account = locator_hex(locator);
        let dek = tokio::task::spawn_blocking(move || {
            match security_framework::passwords::get_generic_password(SERVICE, &account) {
                Ok(value) => Ok(Some(Zeroizing::new(value))),
                Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
                Err(_) => Err(VaultError::ProtectorUnavailable),
            }
        })
        .await
        .map_err(|_| VaultError::ProtectorUnavailable)??;
        let Some(dek) = dek else {
            return Ok(None);
        };
        let bytes: [u8; 32] = dek
            .as_slice()
            .try_into()
            .map_err(|_| VaultError::UnlockFailed)?;
        Ok(Some(Zeroizing::new(bytes)))
    }

    async fn delete(&self, locator: [u8; 16]) -> Result<(), VaultError> {
        let account = locator_hex(locator);
        tokio::task::spawn_blocking(move || {
            security_framework::passwords::delete_generic_password(SERVICE, &account)
                .or_else(|error| map_delete_generic_password_error(error.code()))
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

    #[test]
    fn duplicate_item_status_maps_to_protection_failure() {
        assert_eq!(
            map_add_generic_password_error(ERR_SEC_DUPLICATE_ITEM),
            VaultError::ProtectionFailed
        );
        assert_eq!(
            map_add_generic_password_error(-25300),
            VaultError::ProtectorUnavailable
        );
    }

    #[test]
    fn credential_delete_treats_only_missing_item_as_success() {
        assert_eq!(
            map_delete_generic_password_error(ERR_SEC_ITEM_NOT_FOUND),
            Ok(())
        );
        for status in [ERR_SEC_DUPLICATE_ITEM, -25293, -25308] {
            assert_eq!(
                map_delete_generic_password_error(status),
                Err(VaultError::ProtectorUnavailable)
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn locator_is_canonical_lowercase_hex() {
        assert_eq!(locator_hex([0xab; 16]), "abababababababababababababababab");
    }
}
