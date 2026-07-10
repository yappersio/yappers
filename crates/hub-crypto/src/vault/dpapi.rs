use std::slice;

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;
use zeroize::{Zeroize, Zeroizing};

const MAX_OUTPUT_BYTES: u32 = 4 * 1024;

struct LocalBlob {
    blob: CRYPT_INTEGER_BLOB,
    zeroize: bool,
}

impl LocalBlob {
    fn new(blob: CRYPT_INTEGER_BLOB, zeroize: bool) -> Self {
        Self { blob, zeroize }
    }

    fn copy(&self) -> Result<Vec<u8>, ()> {
        if self.blob.cbData > MAX_OUTPUT_BYTES {
            return Err(());
        }
        if self.blob.cbData == 0 {
            return Ok(Vec::new());
        }
        if self.blob.pbData.is_null() {
            return Err(());
        }

        // The length comes from the Windows API and is already bounded by u32.
        Ok(unsafe { slice::from_raw_parts(self.blob.pbData, self.blob.cbData as usize) }.to_vec())
    }
}

impl Drop for LocalBlob {
    fn drop(&mut self) {
        if self.zeroize && !self.blob.pbData.is_null() && self.blob.cbData != 0 {
            // CryptUnprotectData returns plaintext in a LocalAlloc buffer.
            unsafe {
                slice::from_raw_parts_mut(self.blob.pbData, self.blob.cbData as usize).zeroize();
            }
        }

        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.blob.pbData.cast())));
        }
    }
}

fn input_blob(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB, ()> {
    let cb_data = u32::try_from(bytes.len()).map_err(|_| ())?;
    Ok(CRYPT_INTEGER_BLOB {
        cbData: cb_data,
        pbData: if bytes.is_empty() {
            std::ptr::null_mut()
        } else {
            bytes.as_ptr() as *mut u8
        },
    })
}

fn optional_blob(bytes: &[u8]) -> Result<Option<CRYPT_INTEGER_BLOB>, ()> {
    if bytes.is_empty() {
        Ok(None)
    } else {
        input_blob(bytes).map(Some)
    }
}

pub(super) fn protect(
    plaintext: &[u8],
    optional_entropy: &[u8],
) -> Result<Vec<u8>, super::VaultError> {
    let input = input_blob(plaintext).map_err(|_| super::VaultError::ProtectorUnavailable)?;
    let entropy =
        optional_blob(optional_entropy).map_err(|_| super::VaultError::ProtectorUnavailable)?;
    let mut output = LocalBlob::new(CRYPT_INTEGER_BLOB::default(), false);

    let result = unsafe {
        CryptProtectData(
            &input,
            PCWSTR::null(),
            entropy.as_ref().map(|blob| blob as *const _),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output.blob,
        )
    };
    if result.is_err() {
        return Err(super::VaultError::ProtectorUnavailable);
    }

    output
        .copy()
        .map_err(|_| super::VaultError::ProtectorUnavailable)
}

pub(super) fn unprotect(
    ciphertext: &[u8],
    optional_entropy: &[u8],
) -> Result<Zeroizing<Vec<u8>>, super::VaultError> {
    let input = input_blob(ciphertext).map_err(|_| super::VaultError::UnlockFailed)?;
    let entropy = optional_blob(optional_entropy).map_err(|_| super::VaultError::UnlockFailed)?;
    let mut output = LocalBlob::new(CRYPT_INTEGER_BLOB::default(), true);

    let result = unsafe {
        CryptUnprotectData(
            &input,
            None,
            entropy.as_ref().map(|blob| blob as *const _),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output.blob,
        )
    };
    if result.is_err() {
        return Err(super::VaultError::UnlockFailed);
    }

    output
        .copy()
        .map(Zeroizing::new)
        .map_err(|_| super::VaultError::UnlockFailed)
}
