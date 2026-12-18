//! Binary command bodies carrying a small JSON metadata header and raw bytes.
//!
//! Desktop WebViews send one raw `Uint8Array` body: a four-byte big-endian metadata length,
//! the UTF-8 JSON metadata object, then the bytes. Mobile WebViews without a raw invoke body
//! send the same metadata object with a top-level `data` string holding the bytes in standard
//! base64. Neither shape serializes bytes as JSON numbers. Metadata must be a JSON object and
//! wrapped command metadata must hold a `request` object, so positional arrays can never smuggle
//! arguments past the chat-lock guard.

use serde::de::DeserializeOwned;
use serde_json::Value;
use tauri::ipc::{InvokeBody, Request};

/// The most metadata JSON one binary request may carry (Yapp setup values fit in 16 KiB).
const ENVELOPE_META_MAX_BYTES: usize = 256 * 1024;
const ENVELOPE_PREFIX_BYTES: usize = 4;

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

/// The metadata object of either binary request shape, without copying its bytes, for the
/// chat-lock guard. Non-object metadata or a non-object `request` is refused.
pub(crate) fn envelope_meta(body: &InvokeBody) -> Option<Value> {
    let meta = match body {
        InvokeBody::Raw(raw) => decode_envelope_parts(raw, usize::MAX)?.0,
        InvokeBody::Json(value) => metadata_object(value)?,
    };
    if !meta.is_object() {
        return None;
    }
    if let Some(request) = meta.get("request")
        && !request.is_object()
    {
        return None;
    }
    Some(meta)
}

/// The JSON metadata object without its base64 `data` payload, bounded like the raw header.
fn metadata_object(value: &Value) -> Option<Value> {
    let object = value.as_object()?;
    let mut meta = serde_json::Map::with_capacity(object.len());
    for (key, value) in object {
        if key != "data" {
            meta.insert(key.clone(), value.clone());
        }
    }
    let meta = Value::Object(meta);
    if serde_json::to_vec(&meta).ok()?.len() > ENVELOPE_META_MAX_BYTES {
        return None;
    }
    Some(meta)
}

/// Splits a raw envelope into its metadata object and a borrowed payload slice.
fn decode_envelope_parts(raw: &[u8], max_bytes: usize) -> Option<(Value, &[u8])> {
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
    if !meta.is_object() {
        return None;
    }
    Some((meta, payload))
}

/// The metadata and bytes of one binary command request, bounded to `max_bytes`.
pub(crate) fn binary_payload(request: &Request<'_>, max_bytes: usize) -> Option<(Value, Vec<u8>)> {
    match request.body() {
        InvokeBody::Raw(raw) => {
            let (meta, payload) = decode_envelope_parts(raw, max_bytes)?;
            Some((meta, payload.to_vec()))
        }
        InvokeBody::Json(value) => {
            let meta = metadata_object(value)?;
            let bytes = crate::commands::json_body_bytes(value, "data", max_bytes)?;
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
    let object = meta.as_object()?;
    let request = object.get("request")?;
    if !request.is_object() {
        return None;
    }
    let parsed = serde_json::from_value(request.clone()).ok()?;
    Some((parsed, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_envelope_round_trips_metadata_and_bytes_without_numbers() {
        let meta = serde_json::json!({ "request": { "fileName": "app.xdc" } });
        let raw = encode_envelope(&meta, &[0, 255, 1, 2]);
        let (decoded, bytes) = decode_envelope_parts(&raw, 16).unwrap();
        assert_eq!(decoded, meta);
        assert_eq!(bytes, vec![0, 255, 1, 2]);
    }

    #[test]
    fn an_envelope_refuses_oversize_metadata_payload_truncation_and_non_objects() {
        let meta = serde_json::json!({ "request": {} });
        let raw = encode_envelope(&meta, &[1, 2, 3]);
        assert!(decode_envelope_parts(&raw, 2).is_none());
        assert!(decode_envelope_parts(&raw[..2], 16).is_none());
        let mut long = (ENVELOPE_META_MAX_BYTES as u32 + 1).to_be_bytes().to_vec();
        long.extend_from_slice(&[0; 8]);
        assert!(decode_envelope_parts(&long, usize::MAX).is_none());
        let array = encode_envelope(&serde_json::json!([{ "request": {} }]), &[]);
        assert!(decode_envelope_parts(&array, 16).is_none());
        let nested = encode_envelope(&serde_json::json!({ "request": [] }), &[]);
        assert!(envelope_meta(&InvokeBody::Raw(nested)).is_none());
        let positional = InvokeBody::Json(serde_json::json!([
            { "peerAccountId": "b".repeat(64), "fileName": "x.xdc" }
        ]));
        assert!(envelope_meta(&positional).is_none());
        let bad_request = InvokeBody::Json(serde_json::json!({
            "request": ["b".repeat(64), "x.xdc"],
        }));
        assert!(envelope_meta(&bad_request).is_none());
    }

    #[test]
    fn json_metadata_is_bounded_apart_from_its_base64_payload() {
        let huge = InvokeBody::Json(serde_json::json!({
            "request": { "padding": "x".repeat(ENVELOPE_META_MAX_BYTES + 1) },
            "data": "aGk="
        }));
        assert!(envelope_meta(&huge).is_none());
        let big_data = "A".repeat(300 * 1024);
        let payload = InvokeBody::Json(serde_json::json!({
            "request": { "fileName": "app.xdc" },
            "data": big_data
        }));
        let meta = envelope_meta(&payload).expect("the metadata is small without its data");
        assert!(meta.get("data").is_none());
    }
}
