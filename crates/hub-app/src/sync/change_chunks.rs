//! Decode only individual V1 change chunks, with a cumulative decoded-byte
//! budget. Never pass compressed, document or bundle chunks to Automerge.
use super::DocumentError;
use automerge::{Change, sync::Message};
use std::io::Read;

pub(super) fn decode_changes(
    message: &mut Message,
    limit: usize,
    check_work: &impl Fn() -> Result<(), DocumentError>,
) -> Result<Vec<Change>, DocumentError> {
    let mut used = 0_usize;
    let mut changes = Vec::new();
    let mut normalized = Vec::new();
    for bytes in message.changes.iter() {
        check_work()?;
        let raw = decode_chunk(bytes, limit.saturating_sub(used), check_work)?;
        used = used
            .checked_add(raw.len())
            .ok_or(DocumentError::InvalidOperation)?;
        check_work()?;
        let change =
            Change::from_bytes(raw.clone()).map_err(|_| DocumentError::InvalidOperation)?;
        if change.raw_bytes().get(4..8) != Some(&change.hash().0[..4]) {
            return Err(DocumentError::InvalidOperation);
        }
        check_work()?;
        normalized.push(raw);
        changes.push(change);
    }
    message.changes = normalized.into();
    Ok(changes)
}

fn decode_chunk(
    bytes: &[u8],
    limit: usize,
    check_work: &impl Fn() -> Result<(), DocumentError>,
) -> Result<Vec<u8>, DocumentError> {
    const MAGIC: &[u8] = &[0x85, 0x6f, 0x4a, 0x83];
    if bytes.get(..4) != Some(MAGIC) || !matches!(bytes.get(8), Some(1 | 2)) {
        return Err(DocumentError::InvalidOperation);
    }
    let mut length = 0_u64;
    let mut offset = 9;
    loop {
        let byte = *bytes.get(offset).ok_or(DocumentError::InvalidOperation)?;
        let index = offset - 9;
        if index > 9 || (index == 9 && byte > 1) {
            return Err(DocumentError::InvalidOperation);
        }
        length |= u64::from(byte & 0x7f) << (7 * index);
        offset += 1;
        if byte & 0x80 == 0 {
            break;
        }
    }
    if usize::try_from(length).ok() != Some(bytes.len() - offset) {
        return Err(DocumentError::InvalidOperation);
    }
    let exceeded = || DocumentError::DocumentBytesLimit {
        actual: limit.saturating_add(1),
        limit,
    };
    if bytes[8] == 1 {
        if bytes.len() > limit {
            return Err(exceeded());
        }
        return Ok(bytes.to_vec());
    }
    let mut decoder = flate2::bufread::DeflateDecoder::new(&bytes[offset..]);
    let mut body = Vec::new();
    let mut buffer = [0_u8; 8_192];
    loop {
        check_work()?;
        // One extra byte detects overflow, without expanding the rest of a bomb.
        let wanted = buffer
            .len()
            .min(limit.saturating_sub(body.len()).saturating_add(1));
        let count = decoder
            .read(&mut buffer[..wanted])
            .map_err(|_| DocumentError::InvalidOperation)?;
        if count == 0 {
            break;
        }
        if body.len().saturating_add(count) > limit {
            return Err(exceeded());
        }
        body.extend_from_slice(&buffer[..count]);
    }
    if !decoder.into_inner().is_empty() {
        return Err(DocumentError::InvalidOperation);
    }
    let mut raw = bytes[..8].to_vec();
    raw.push(1);
    let mut length = body.len();
    loop {
        let byte = (length & 0x7f) as u8;
        length >>= 7;
        raw.push(byte | if length == 0 { 0 } else { 0x80 });
        if length == 0 {
            break;
        }
    }
    if raw.len().saturating_add(body.len()) > limit {
        return Err(exceeded());
    }
    raw.extend(body);
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, io::Write};

    fn compressed(body: &[u8]) -> Vec<u8> {
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        encoder.write_all(body).unwrap();
        let body = encoder.finish().unwrap();
        let mut bytes = vec![0x85, 0x6f, 0x4a, 0x83, 0, 0, 0, 0, 2];
        let mut len = body.len();
        loop {
            let byte = (len & 127) as u8;
            len >>= 7;
            bytes.push(byte | if len == 0 { 0 } else { 128 });
            if len == 0 {
                break;
            }
        }
        bytes.extend(body);
        bytes
    }

    #[test]
    fn compressed_changes_round_trip_and_share_one_decoded_budget() {
        use automerge::{AutoCommit, ROOT, sync::MessageVersion, transaction::Transactable};
        let mut doc = AutoCommit::new();
        doc.put(
            ROOT,
            "bytes",
            automerge::ScalarValue::Bytes(vec![7; 32 * 1024]),
        )
        .unwrap();
        doc.commit();
        let mut change = doc.get_last_local_change().unwrap();
        let raw = change.raw_bytes().to_vec();
        let compressed = change.bytes().into_owned();
        assert_eq!(compressed[8], 2);
        let message = |chunks: Vec<Vec<u8>>| Message {
            heads: vec![change.hash()],
            need: vec![],
            have: vec![],
            changes: chunks.into(),
            flags: None,
            version: MessageVersion::V1,
        };
        let mut valid = message(vec![compressed.clone()]);
        let decoded = decode_changes(&mut valid, raw.len(), &|| Ok(())).unwrap();
        assert_eq!(decoded[0].raw_bytes(), raw);
        assert_eq!(valid.changes.iter().next().unwrap(), raw.as_slice());
        let mut oversized = message(vec![compressed.clone(), compressed]);
        assert!(matches!(
            decode_changes(&mut oversized, raw.len(), &|| Ok(())),
            Err(DocumentError::DocumentBytesLimit { .. })
        ));
    }

    #[test]
    fn expansion_stops_at_limit_before_automerge_parses_the_body() {
        let bomb = compressed(&vec![0; 4 * 1024 * 1024]);
        let checks = Cell::new(0);
        let result = decode_chunk(&bomb, 32 * 1024, &|| {
            checks.set(checks.get() + 1);
            Ok(())
        });
        assert!(matches!(
            result,
            Err(DocumentError::DocumentBytesLimit { .. })
        ));
        assert!(checks.get() <= 5);
    }

    #[test]
    fn decoding_stops_when_worker_deadline_expires() {
        let bomb = compressed(&vec![0; 1024 * 1024]);
        let checks = Cell::new(0);
        let result = decode_chunk(&bomb, 2 * 1024 * 1024, &|| {
            checks.set(checks.get() + 1);
            if checks.get() == 3 {
                Err(DocumentError::WorkDeadline)
            } else {
                Ok(())
            }
        });
        assert!(matches!(result, Err(DocumentError::WorkDeadline)));
        assert_eq!(checks.get(), 3);
    }

    #[test]
    fn unsupported_and_truncated_chunk_forms_are_refused() {
        for kind in [0, 3, 255] {
            let mut bytes = compressed(b"data");
            bytes[8] = kind;
            assert!(decode_chunk(&bytes, 1024, &|| Ok(())).is_err());
        }
        let mut bytes = compressed(b"data");
        bytes.pop();
        assert!(decode_chunk(&bytes, 1024, &|| Ok(())).is_err());
    }
}
