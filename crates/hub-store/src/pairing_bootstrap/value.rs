use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    pairing_bootstrap::PairingBootstrapBundle,
};

use super::{
    PairingBootstrapSnapshot, PairingBootstrapStage, PairingBootstrapStoreError,
    ready::{READY_STATE_BYTES, decode_ready_state, encode_ready_state, validate_ready_state},
};

const VALUE_VERSION: u16 = 1;
const VALUE_HEADER_BYTES: usize = 12;
pub(super) const MAX_PAIRING_BOOTSTRAP_VALUE_BYTES: usize =
    VALUE_HEADER_BYTES + hub_core::limits::PAIRING_BOOTSTRAP_BUNDLE_BYTES + READY_STATE_BYTES;

pub(crate) fn encode_value(
    snapshot: &PairingBootstrapSnapshot,
) -> Result<Vec<u8>, PairingBootstrapStoreError> {
    match (snapshot.stage, snapshot.ready.as_ref()) {
        (PairingBootstrapStage::CatchingUp | PairingBootstrapStage::HistoryUnavailable, None) => {}
        (PairingBootstrapStage::Ready, Some(ready)) => {
            validate_ready_state(&snapshot.bundle, ready)?;
        }
        _ => return Err(PairingBootstrapStoreError::InvalidBootstrap),
    }
    let bundle = encode_canonical_body(&snapshot.bundle)
        .map_err(|_| PairingBootstrapStoreError::InvalidBootstrap)?;
    let bundle_length =
        u32::try_from(bundle.len()).map_err(|_| PairingBootstrapStoreError::InvalidBootstrap)?;
    let ready_length = if snapshot.ready.is_some() {
        READY_STATE_BYTES as u32
    } else {
        0
    };
    let mut encoded = Vec::with_capacity(VALUE_HEADER_BYTES + bundle.len() + ready_length as usize);
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&(snapshot.stage as u16).to_be_bytes());
    encoded.extend_from_slice(&bundle_length.to_be_bytes());
    encoded.extend_from_slice(&ready_length.to_be_bytes());
    encoded.extend_from_slice(&bundle);
    if let Some(ready) = snapshot.ready.as_ref() {
        encode_ready_state(&mut encoded, ready);
    }
    Ok(encoded)
}

pub(super) fn decode_value(
    encoded: &[u8],
    account_id: AccountId,
) -> Result<PairingBootstrapSnapshot, PairingBootstrapStoreError> {
    if encoded.len() < VALUE_HEADER_BYTES || encoded.len() > MAX_PAIRING_BOOTSTRAP_VALUE_BYTES {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap value length is invalid",
        ));
    }
    let version = u16::from_be_bytes(encoded[0..2].try_into().expect("fixed version"));
    let stage = u16::from_be_bytes(encoded[2..4].try_into().expect("fixed stage"));
    let bundle_length =
        u32::from_be_bytes(encoded[4..8].try_into().expect("fixed bundle length")) as usize;
    let ready_length =
        u32::from_be_bytes(encoded[8..12].try_into().expect("fixed ready length")) as usize;
    if version != VALUE_VERSION
        || VALUE_HEADER_BYTES
            .checked_add(bundle_length)
            .and_then(|length| length.checked_add(ready_length))
            .is_none_or(|expected| encoded.len() != expected)
        || !matches!(ready_length, 0 | READY_STATE_BYTES)
    {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap value layout is invalid",
        ));
    }
    let bundle_end = VALUE_HEADER_BYTES + bundle_length;
    let bundle =
        decode_canonical_body::<PairingBootstrapBundle>(&encoded[VALUE_HEADER_BYTES..bundle_end])
            .map_err(|_| PairingBootstrapStoreError::Corrupt("pairing bootstrap body is invalid"))?;
    if bundle.manifest.id_body.account_id != account_id {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap account key mismatches body",
        ));
    }
    let stage = PairingBootstrapStage::from_u16(stage)?;
    let ready = match ready_length {
        0 => None,
        READY_STATE_BYTES => Some(decode_ready_state(&encoded[bundle_end..])?),
        _ => unreachable!("ready length checked above"),
    };
    match (stage, ready.as_ref()) {
        (PairingBootstrapStage::CatchingUp | PairingBootstrapStage::HistoryUnavailable, None) => {}
        (PairingBootstrapStage::Ready, Some(ready)) => validate_ready_state(&bundle, ready)
            .map_err(|_| PairingBootstrapStoreError::Corrupt("ready pairing state is invalid"))?,
        _ => {
            return Err(PairingBootstrapStoreError::Corrupt(
                "pairing bootstrap stage and ready state disagree",
            ));
        }
    }
    Ok(PairingBootstrapSnapshot {
        stage,
        ready,
        bundle,
    })
}
