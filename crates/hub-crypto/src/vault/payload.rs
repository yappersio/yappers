use hub_core::ids::{AccountId, DeviceId};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{AccountMnemonic, DeviceKeyBundle, IrohEndpointSecret, data_at_rest::DataAtRestKey};

use super::{
    record::{VaultProtectorKind, VaultRecord, VaultRecordKind},
    recovery::DeviceRecoveryMaterial,
    types::{DeviceVaultSession, PasswordKdfParams, RootVaultSession, VaultError},
};

const PAYLOAD_AAD_DOMAIN: &[u8] = b"hub.vault-payload-aad.v1";
const PASSWORD_WRAP_AAD_DOMAIN: &[u8] = b"hub.vault-password-wrap-aad.v1";
const DPAPI_ENTROPY_DOMAIN: &[u8] = b"hub.vault-dpapi-entropy.v1";
/// The device payload layout this build writes.
const DEVICE_PAYLOAD_VERSION: u16 = 1;

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct RootPayload {
    version: u16,
    mnemonic: String,
}

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct DevicePayload {
    version: u16,
    device_id: [u8; 32],
    device_generation: u32,
    signing_seed: [u8; 32],
    encryption_secret: [u8; 32],
    iroh_endpoint_secret: [u8; 32],
    /// The root-derived material the device vault keeps (SEC-2). `None` on a
    /// device that holds no account root.
    recovery: Option<DeviceRecoveryMaterial>,
}

#[derive(Serialize)]
struct DevicePayloadRef<'a> {
    version: u16,
    device_id: [u8; 32],
    device_generation: u32,
    signing_seed: &'a [u8; 32],
    encryption_secret: &'a [u8; 32],
    iroh_endpoint_secret: &'a [u8; 32],
    recovery: Option<&'a DeviceRecoveryMaterial>,
}

/// The 0.0.1 device payload shape. This build never opens it: parsing it only
/// lets [`decode_device_session`] name the pre-release generation instead of
/// reporting good data as damaged.
#[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
struct PreBaselineDevicePayload {
    version: u16,
    device_id: [u8; 32],
    device_generation: u32,
    signing_seed: [u8; 32],
    encryption_secret: [u8; 32],
    iroh_endpoint_secret: [u8; 32],
}

#[derive(Serialize)]
struct VaultContext {
    version: u16,
    kind: VaultRecordKind,
    account_id: AccountId,
    protector_kind: VaultProtectorKind,
}

#[derive(Serialize)]
struct PasswordWrapContext {
    context: VaultContext,
    params: PasswordKdfParams,
    salt: [u8; 16],
}

pub(super) struct EncodedVaultPayload(Zeroizing<Vec<u8>>);

impl AsRef<[u8]> for EncodedVaultPayload {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

#[cfg(test)]
impl EncodedVaultPayload {
    pub(super) fn push_for_test(&mut self, byte: u8) {
        self.0.push(byte);
    }
}

pub(super) fn encode_root_payload(
    mnemonic: &AccountMnemonic,
) -> Result<EncodedVaultPayload, VaultError> {
    let mut exposed = mnemonic.expose_words();
    encode_secret(&RootPayload {
        version: 1,
        mnemonic: std::mem::take(&mut *exposed),
    })
}

pub(super) fn encode_device_payload(
    device: &DeviceKeyBundle,
    iroh_endpoint_secret: &IrohEndpointSecret,
    recovery: Option<&DeviceRecoveryMaterial>,
) -> Result<EncodedVaultPayload, VaultError> {
    let (signing_seed, encryption_secret) = device.secret_parts();
    let endpoint_secret = iroh_endpoint_secret.to_bytes();
    encode_secret(&DevicePayloadRef {
        version: DEVICE_PAYLOAD_VERSION,
        device_id: device.device_id().into_bytes(),
        device_generation: device.generation(),
        signing_seed: &signing_seed,
        encryption_secret: &encryption_secret,
        iroh_endpoint_secret: &endpoint_secret,
        recovery,
    })
}

fn encode_secret<T: Serialize>(value: &T) -> Result<EncodedVaultPayload, VaultError> {
    postcard::to_allocvec(value)
        .map(Zeroizing::new)
        .map(EncodedVaultPayload)
        .map_err(|_| VaultError::InvalidPayload)
}

pub(super) fn decode_root_session(
    account_id: AccountId,
    plaintext: &[u8],
) -> Result<RootVaultSession, VaultError> {
    let payload = decode_secret::<RootPayload>(plaintext)?;
    if payload.version > 1 {
        return Err(VaultError::NeedsNewerApp("a root vault payload"));
    }
    if payload.version != 1 {
        return Err(VaultError::InvalidPayload);
    }
    let mnemonic =
        AccountMnemonic::import(&payload.mnemonic).map_err(|_| VaultError::InvalidPayload)?;
    let root = mnemonic
        .derive_root_signing_key()
        .map_err(|_| VaultError::InvalidPayload)?;
    if root.account_id() != account_id {
        return Err(VaultError::InvalidPayload);
    }
    Ok(RootVaultSession {
        mnemonic,
        root,
        unlocked_at: std::time::Instant::now(),
    })
}

pub(super) fn decode_device_session(
    account_id: AccountId,
    plaintext: &[u8],
) -> Result<DeviceVaultSession, VaultError> {
    let (version, _) =
        postcard::take_from_bytes::<u16>(plaintext).map_err(|_| VaultError::InvalidPayload)?;
    if version > DEVICE_PAYLOAD_VERSION {
        return Err(VaultError::NeedsNewerApp("a device vault payload"));
    }
    if version != DEVICE_PAYLOAD_VERSION {
        return Err(VaultError::InvalidPayload);
    }
    let mut payload = match decode_secret::<DevicePayload>(plaintext) {
        Ok(payload) => payload,
        Err(error) => {
            if is_pre_baseline_device_payload(plaintext) {
                return Err(VaultError::OlderFormat(
                    "a pre-release device vault payload",
                ));
            }
            return Err(error);
        }
    };
    if payload
        .recovery
        .as_ref()
        .is_some_and(|recovery| recovery.account_id() != account_id)
    {
        return Err(VaultError::InvalidPayload);
    }
    let device = DeviceKeyBundle::from_secret_parts(
        DeviceId::from_bytes(payload.device_id),
        payload.device_generation,
        Zeroizing::new(std::mem::take(&mut payload.signing_seed)),
        Zeroizing::new(std::mem::take(&mut payload.encryption_secret)),
    )
    .map_err(|_| VaultError::InvalidPayload)?;
    let iroh_endpoint_secret =
        IrohEndpointSecret::from_bytes(std::mem::take(&mut payload.iroh_endpoint_secret));
    Ok(DeviceVaultSession {
        device,
        recovery: payload.recovery.take(),
        opened_binding: None,
        iroh_endpoint_secret,
    })
}

pub(super) fn validate_plaintext(
    kind: VaultRecordKind,
    account_id: AccountId,
    plaintext: &[u8],
) -> Result<(), VaultError> {
    match kind {
        VaultRecordKind::Root => decode_root_session(account_id, plaintext).map(|_| ()),
        VaultRecordKind::Device => decode_device_session(account_id, plaintext).map(|_| ()),
        VaultRecordKind::DataKey => decode_data_key(account_id, plaintext).map(|_| ()),
    }
}

/// The fixed account the data-at-rest key's record names: the key belongs to the install, which
/// exists before any account.
pub const DATA_KEY_ACCOUNT: AccountId =
    AccountId::from_bytes(*b"yappers install data key\0\0\0\0\0\0\0\0");

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct DataKeyPayload {
    version: u16,
    key: [u8; 32],
}

pub(super) fn encode_data_key(key: &DataAtRestKey) -> Result<EncodedVaultPayload, VaultError> {
    encode_secret(&DataKeyPayload {
        version: 1,
        key: *key.expose(),
    })
}

pub(super) fn decode_data_key(
    account_id: AccountId,
    plaintext: &[u8],
) -> Result<DataAtRestKey, VaultError> {
    if account_id != DATA_KEY_ACCOUNT {
        return Err(VaultError::InvalidPayload);
    }
    let mut payload = decode_secret::<DataKeyPayload>(plaintext)?;
    if payload.version > 1 {
        return Err(VaultError::NeedsNewerApp("a data key payload"));
    }
    if payload.version != 1 {
        return Err(VaultError::InvalidPayload);
    }
    Ok(DataAtRestKey::from_bytes(Zeroizing::new(std::mem::take(
        &mut payload.key,
    ))))
}

/// Whether `plaintext` is exactly the 0.0.1 six-field device payload. It is
/// recognized only to answer the typed older-format error, never opened.
fn is_pre_baseline_device_payload(plaintext: &[u8]) -> bool {
    postcard::take_from_bytes::<PreBaselineDevicePayload>(plaintext).is_ok_and(
        |(payload, trailing)| payload.version == DEVICE_PAYLOAD_VERSION && trailing.is_empty(),
    )
}

fn decode_secret<T>(plaintext: &[u8]) -> Result<T, VaultError>
where
    T: DeserializeOwned + Serialize,
{
    let (payload, trailing) =
        postcard::take_from_bytes::<T>(plaintext).map_err(|_| VaultError::InvalidPayload)?;
    if !trailing.is_empty() {
        return Err(VaultError::InvalidPayload);
    }
    let canonical =
        Zeroizing::new(postcard::to_allocvec(&payload).map_err(|_| VaultError::InvalidPayload)?);
    if canonical.as_slice() != plaintext {
        return Err(VaultError::InvalidPayload);
    }
    Ok(payload)
}

pub(super) fn payload_aad(
    kind: VaultRecordKind,
    account_id: AccountId,
    protector_kind: VaultProtectorKind,
) -> Result<Vec<u8>, VaultError> {
    encode_context(
        PAYLOAD_AAD_DOMAIN,
        &VaultContext {
            version: VaultRecord::VERSION,
            kind,
            account_id,
            protector_kind,
        },
    )
}

pub(super) fn password_wrap_aad(
    kind: VaultRecordKind,
    account_id: AccountId,
    params: PasswordKdfParams,
    salt: [u8; 16],
) -> Result<Vec<u8>, VaultError> {
    encode_context(
        PASSWORD_WRAP_AAD_DOMAIN,
        &PasswordWrapContext {
            context: VaultContext {
                version: VaultRecord::VERSION,
                kind,
                account_id,
                protector_kind: VaultProtectorKind::PasswordArgon2id,
            },
            params,
            salt,
        },
    )
}

pub(super) fn dpapi_entropy(
    kind: VaultRecordKind,
    account_id: AccountId,
) -> Result<Vec<u8>, VaultError> {
    encode_context(
        DPAPI_ENTROPY_DOMAIN,
        &VaultContext {
            version: VaultRecord::VERSION,
            kind,
            account_id,
            protector_kind: VaultProtectorKind::WindowsUserDpapi,
        },
    )
}

fn encode_context<T: Serialize>(domain: &[u8], value: &T) -> Result<Vec<u8>, VaultError> {
    let encoded = postcard::to_allocvec(value).map_err(|_| VaultError::InvalidRecord)?;
    let mut context = Vec::with_capacity(domain.len() + encoded.len());
    context.extend_from_slice(domain);
    context.extend_from_slice(&encoded);
    Ok(context)
}
