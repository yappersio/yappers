//! Independent root friend-history proof; endpoint checks precede account lookup.
#![deny(
    warnings,
    missing_docs,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use crate::CryptoError;

/// Verifies the restoring root's canonical proof against both actual TLS endpoints.
pub fn verify_friend_recovery_read(
    request: &hub_core::friend_recovery::RecoveryReadRequest,
    authenticated_claimant: hub_core::ids::IrohEndpointId,
    service: hub_core::ids::IrohEndpointId,
    now_ms: u64,
) -> Result<(), CryptoError> {
    request
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let expires = request
        .unsigned
        .ext
        .expires_at_ms
        .ok_or(CryptoError::InvalidProtocolBody)?;
    let skew = hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    if expires.saturating_add(skew) <= now_ms
        || expires
            > now_ms.saturating_add(hub_core::friend_recovery::RECOVERY_REQUEST_WINDOW_MS + skew)
    {
        return Err(CryptoError::InvalidProtocolBody);
    }
    if request.unsigned.claimant_endpoint_id != authenticated_claimant
        || request.unsigned.service_endpoint_id != service
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    crate::signing::verify_canonical(
        hub_core::wire::Ed25519PublicKey::from_bytes(*request.unsigned.account_id.as_bytes()),
        hub_core::domains::SignatureDomain::FriendRecoveryRead,
        &request.unsigned,
        request.root_signature,
    )
}

#[cfg(test)]
mod tests {
    //! A retired label or frame code cannot authorize the current friend stream.
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use hub_core::{
        codec::{decode_canonical_body, encode_canonical_body, encode_wire_frame},
        friend_recovery::{
            FriendRecoveryFrame, FriendRecoveryKind, RecoveryReadRequest, RecoveryReadUnsigned,
        },
        ids::IrohEndpointId,
        wire::WireVersion,
    };
    fn golden(name: &str) -> Vec<u8> {
        let prefix = format!("{name}=");
        let hex = include_str!("../../../testdata/wire-protocol/friend-recovery-vectors.txt")
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .unwrap();
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }
    fn preimage(label: &[u8], code: u16, body: &[u8]) -> Vec<u8> {
        [
            b"HUBSIG\0\0".as_slice(),
            &(label.len() as u16).to_be_bytes(),
            label,
            &1_u16.to_be_bytes(),
            &code.to_be_bytes(),
            &(body.len() as u32).to_be_bytes(),
            body,
        ]
        .concat()
    }
    #[test]
    fn current_friend_label_and_frame_binding_match_the_independent_signature() {
        let root = crate::RootSigningKey::from_seed(zeroize::Zeroizing::new([9; 32]));
        let claimant = IrohEndpointId::from_bytes([2; 32]);
        let service = IrohEndpointId::from_bytes([3; 32]);
        let unsigned = RecoveryReadUnsigned {
            version: WireVersion::new(),
            request_id: [4; 16],
            account_id: root.account_id(),
            service_endpoint_id: service,
            claimant_endpoint_id: claimant,
            nonce: [5; 32],
            expected: None,
            after: None,
            limit: 512,
            ext: Default::default(),
        };
        let request = root.sign_friend_recovery_read(unsigned).unwrap();
        assert_eq!(root.account_id().as_bytes(), golden("account").as_slice());
        assert_eq!(
            encode_canonical_body(&request.unsigned).unwrap(),
            golden("read-unsigned")
        );
        assert_eq!(
            request.root_signature.as_bytes(),
            golden("read-signature").as_slice()
        );
        let mut fresh = request.clone();
        fresh.unsigned.ext.expires_at_ms = Some(
            hub_core::time::unix_now_ms_saturating()
                + hub_core::friend_recovery::RECOVERY_REQUEST_WINDOW_MS,
        );
        let fresh = root.sign_friend_recovery_read(fresh.unsigned).unwrap();
        verify_friend_recovery_read(
            &fresh,
            claimant,
            service,
            hub_core::time::unix_now_ms_saturating(),
        )
        .unwrap();
        assert!(
            verify_friend_recovery_read(
                &fresh,
                claimant,
                service,
                fresh.unsigned.ext.expires_at_ms.unwrap()
                    + hub_core::limits::ALLOWED_CLOCK_SKEW_MS
                    + 1,
            )
            .is_err(),
            "an old root-signed read is not replayable later"
        );
        let frame = FriendRecoveryFrame {
            kind: FriendRecoveryKind::READ,
            request_id: [4; 16],
            payload: hub_core::bounded::BoundedBytes::new(encode_canonical_body(&request).unwrap())
                .unwrap(),
            ext: Default::default(),
        };
        assert_eq!(encode_canonical_body(&frame).unwrap(), golden("read-frame"));
        let wire = encode_wire_frame(&frame).unwrap();
        assert_eq!(
            hub_core::frame::FrameHeader::decode(&wire)
                .unwrap()
                .message_type()
                .code(),
            0x002c
        );
        let body = encode_canonical_body(&request.unsigned).unwrap();
        for (label, code) in [
            (b"hub.mailbox-recovery-read-signature.v1".as_slice(), 0x002c),
            (b"hub.friend-recovery-read-signature.v1".as_slice(), 0x000c),
            (b"hub.mailbox-recovery-read-signature.v1".as_slice(), 0x000c),
        ] {
            let mut replay = request.clone();
            replay.root_signature = root.sign_mailbox_bytes(&preimage(label, code, &body));
            assert!(
                verify_friend_recovery_read(
                    &replay,
                    claimant,
                    service,
                    hub_core::time::unix_now_ms_saturating(),
                )
                .is_err()
            );
        }
        let mut foreign = request;
        foreign.root_signature =
            crate::RootSigningKey::from_seed(zeroize::Zeroizing::new([10; 32])).sign_mailbox_bytes(
                &preimage(b"hub.friend-recovery-read-signature.v1", 0x002c, &body),
            );
        assert!(
            verify_friend_recovery_read(
                &foreign,
                claimant,
                service,
                hub_core::time::unix_now_ms_saturating(),
            )
            .is_err()
        );
    }
    #[test]
    fn request_freshness_allows_clock_skew_and_replay_cache_refuses_duplicates() {
        use hub_core::{
            friend_recovery::{RECOVERY_REQUEST_WINDOW_MS, RecoveryReadUnsigned},
            limits::ALLOWED_CLOCK_SKEW_MS,
            wire::WireVersion,
        };
        let root = crate::RootSigningKey::from_seed(zeroize::Zeroizing::new([9; 32]));
        let claimant = IrohEndpointId::from_bytes([2; 32]);
        let service = IrohEndpointId::from_bytes([3; 32]);
        let now = hub_core::time::unix_now_ms_saturating();
        let unsigned = |expiry: u64| RecoveryReadUnsigned {
            version: WireVersion::new(),
            request_id: [4; 16],
            account_id: root.account_id(),
            service_endpoint_id: service,
            claimant_endpoint_id: claimant,
            nonce: [5; 32],
            expected: None,
            after: None,
            limit: 512,
            ext: hub_core::friend_recovery::RecoveryReadExt {
                expires_at_ms: Some(expiry),
                ..Default::default()
            },
        };
        let fast = root
            .sign_friend_recovery_read(unsigned(
                now + ALLOWED_CLOCK_SKEW_MS / 2 + RECOVERY_REQUEST_WINDOW_MS,
            ))
            .unwrap();
        verify_friend_recovery_read(&fast, claimant, service, now).unwrap();
        let slow = root
            .sign_friend_recovery_read(unsigned(
                now.saturating_sub(ALLOWED_CLOCK_SKEW_MS / 2) + RECOVERY_REQUEST_WINDOW_MS,
            ))
            .unwrap();
        verify_friend_recovery_read(&slow, claimant, service, now).unwrap();
        let fresh = root
            .sign_friend_recovery_read(unsigned(now + RECOVERY_REQUEST_WINDOW_MS))
            .unwrap();
        assert!(
            verify_friend_recovery_read(
                &fresh,
                claimant,
                service,
                now + RECOVERY_REQUEST_WINDOW_MS + ALLOWED_CLOCK_SKEW_MS + 1,
            )
            .is_err()
        );
        // A replay of the same signed request inside its window is refused; a fresh signed
        // request of the same restore (same nonce) is served.
        let keep = RECOVERY_REQUEST_WINDOW_MS + ALLOWED_CLOCK_SKEW_MS * 2;
        let account = fresh.unsigned.account_id;
        assert!(crate::replay::consume_signed_request(
            account,
            *fresh.root_signature.as_bytes(),
            now,
            keep
        ));
        assert!(!crate::replay::consume_signed_request(
            account,
            *fresh.root_signature.as_bytes(),
            now + 1,
            keep
        ));
        assert!(crate::replay::consume_signed_request(
            account,
            *fast.root_signature.as_bytes(),
            now + 1,
            keep
        ));
        assert!(crate::replay::consume_signed_request(
            account,
            *fresh.root_signature.as_bytes(),
            now + keep + 1,
            keep
        ));
    }

    #[test]
    fn discovery_opt_in_is_covered_by_the_existing_root_signature() {
        let root = crate::RootSigningKey::from_seed(zeroize::Zeroizing::new([9; 32]));
        let frame: FriendRecoveryFrame = decode_canonical_body(&golden("read-frame")).unwrap();
        let mut request: RecoveryReadRequest =
            decode_canonical_body(frame.payload.as_slice()).unwrap();
        request.unsigned.ext.friend_discovery = Some(true);
        request.unsigned.ext.expires_at_ms = Some(
            hub_core::time::unix_now_ms_saturating()
                + hub_core::friend_recovery::RECOVERY_REQUEST_WINDOW_MS,
        );
        let mut signed = root.sign_friend_recovery_read(request.unsigned).unwrap();
        let claimant = signed.unsigned.claimant_endpoint_id;
        let service = signed.unsigned.service_endpoint_id;
        verify_friend_recovery_read(
            &signed,
            claimant,
            service,
            hub_core::time::unix_now_ms_saturating(),
        )
        .unwrap();
        signed.unsigned.ext.friend_discovery = None;
        assert!(
            verify_friend_recovery_read(
                &signed,
                claimant,
                service,
                hub_core::time::unix_now_ms_saturating(),
            )
            .is_err()
        );
    }
}
