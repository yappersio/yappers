//! Binary command bodies carrying a small JSON metadata header and raw bytes.
//!
//! Desktop WebViews send one raw `Uint8Array` body: a four-byte big-endian metadata length,
//! the UTF-8 JSON metadata, then the bytes. Mobile WebViews without a raw invoke body send the
//! same metadata object with a top-level `data` string holding the bytes in standard base64.
//! Neither shape serializes bytes as JSON numbers.

use serde::de::DeserializeOwned;
use serde_json::Value;
use tauri::ipc::{InvokeBody, Request};

/// The most metadata JSON one binary request may carry (Yapp setup values fit in 16 KiB).
const ENVELOPE_META_MAX_BYTES: usize = 256 * 1024;
const ENVELOPE_PREFIX_BYTES: usize = 4;

/// The metadata wrapper of a command whose arguments live in `request`.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct RequestEnvelope<T> {
    pub(crate) request: T,
}

/// Encodes a metadata header and bytes into the raw request body.
#[cfg(test)]
pub(crate) fn encode_envelope(meta: &Value, bytes: &[u8]) -> Vec<u8> {
    let header = serde_json::to_vec(meta).expect("test metadata serializes");
    let mut out = Vec::with_capacity(ENVELOPE_PREFIX_BYTES + header.len() + bytes.len());
    out.extend_from_slice(&(header.len() as u32).to_be_bytes());
    out.extend_from_slice(&header);
    out.extend_from_slice(bytes);
    out
}

/// The metadata JSON of either binary request shape, for the chat-lock guard.
pub(crate) fn envelope_meta(body: &InvokeBody) -> Option<Value> {
    match body {
        InvokeBody::Raw(raw) => decode_envelope(raw, usize::MAX).map(|(meta, _)| meta),
        InvokeBody::Json(value) => {
            let mut meta = value.clone();
            if let Some(object) = meta.as_object_mut() {
                object.remove("data");
            }
            Some(meta)
        }
    }
}

fn decode_envelope(raw: &[u8], max_bytes: usize) -> Option<(Value, Vec<u8>)> {
    let prefix: [u8; ENVELOPE_PREFIX_BYTES] = raw.get(..ENVELOPE_PREFIX_BYTES)?.try_into().ok()?;
    let header_len = usize::try_from(u32::from_be_bytes(prefix)).ok()?;
    if header_len > ENVELOPE_META_MAX_BYTES {
        return None;
    }
    let payload_start = ENVELOPE_PREFIX_BYTES.checked_add(header_len)?;
    let header = raw.get(ENVELOPE_PREFIX_BYTES..payload_start)?;
    let payload = raw.get(payload_start..)?;
    if payload.len() > max_bytes {
        return None;
    }
    let meta: Value = serde_json::from_slice(header).ok()?;
    Some((meta, payload.to_vec()))
}

/// The metadata and bytes of one binary command request, bounded to `max_bytes`.
pub(crate) fn binary_payload(request: &Request<'_>, max_bytes: usize) -> Option<(Value, Vec<u8>)> {
    match request.body() {
        InvokeBody::Raw(raw) => decode_envelope(raw, max_bytes),
        InvokeBody::Json(value) => {
            let bytes = crate::commands::json_body_bytes(value, "data", max_bytes)?;
            let mut meta = value.clone();
            if let Some(object) = meta.as_object_mut() {
                object.remove("data");
            }
            Some((meta, bytes))
        }
    }
}

/// Parses a binary request whose metadata is the JSON object itself.
pub(crate) fn parse_binary<T: DeserializeOwned>(
    request: &Request<'_>,
    max_bytes: usize,
) -> Option<(T, Vec<u8>)> {
    let (meta, bytes) = binary_payload(request, max_bytes)?;
    let parsed = serde_json::from_value(meta).ok()?;
    Some((parsed, bytes))
}

/// Parses a binary request whose metadata is wrapped in `{"request": ...}`.
pub(crate) fn parse_binary_request<T: DeserializeOwned>(
    request: &Request<'_>,
    max_bytes: usize,
) -> Option<(T, Vec<u8>)> {
    let (meta, bytes) = binary_payload(request, max_bytes)?;
    let wrapped: RequestEnvelope<T> = serde_json::from_value(meta).ok()?;
    Some((wrapped.request, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_envelope_round_trips_metadata_and_bytes_without_numbers() {
        let meta = serde_json::json!({ "request": { "fileName": "app.xdc" } });
        let raw = encode_envelope(&meta, &[0, 255, 1, 2]);
        let (decoded, bytes) = decode_envelope(&raw, 16).unwrap();
        assert_eq!(decoded, meta);
        assert_eq!(bytes, vec![0, 255, 1, 2]);
    }

    #[test]
    fn an_envelope_refuses_oversize_metadata_payload_or_truncated_prefix() {
        let meta = serde_json::json!({ "request": {} });
        let raw = encode_envelope(&meta, &[1, 2, 3]);
        assert!(decode_envelope(&raw, 2).is_none());
        assert!(decode_envelope(&raw[..2], 16).is_none());
        let mut long = (ENVELOPE_META_MAX_BYTES as u32 + 1).to_be_bytes().to_vec();
        long.extend_from_slice(&[0; 8]);
        assert!(decode_envelope(&long, usize::MAX).is_none());
    }
}
