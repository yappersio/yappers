//! Account, device, session, and vault cryptography boundary.
//!
//! Backend types stay private. Public APIs expose only protocol wire types and
//! redacted errors.

mod provider;

pub mod device;
pub mod entropy;
pub mod error;
pub mod root;
pub mod seed;
pub mod signing;

pub use device::{DeviceEncryptionKey, DeviceKeyBundle, DeviceSigningKey};
pub use entropy::{EntropySource, OsEntropy};
pub use error::{CryptoError, EntropyError};
pub use root::RootSigningKey;
pub use seed::AccountMnemonic;
pub use signing::{
    verify_device_operation, verify_manifest_checkpoint, verify_root_governance,
    verify_transport_binding,
};

pub const CRATE_ROLE: &str = "keys, signatures, encryption, and vault boundary";
