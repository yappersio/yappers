use hub_core::ids::{AccountId, DeliveryId, PacketId};

use super::*;
use crate::{EntropyError, provider::unwrap_content_key};

#[test]
fn local_message_roundtrip_encoding_and_debug_are_bounded_and_redacted() {
    let (device, binding) = fixture(1);
    assert_eq!(binding.admitted_at_ms(), 1_784_153_600_100);
    let mut entropy = FillEntropy(10);
    let message =
        seal_local_message(&device, &binding, b"private message body", &mut entropy).unwrap();
    let encoded = message.encode().unwrap();
    assert!(encoded.len() <= MAX_SEALED_LOCAL_MESSAGE_BYTES);
    let decoded = SealedLocalMessage::decode(&encoded).unwrap();
    assert_eq!(decoded, message);
    assert_eq!(
        open_local_message(&device, &binding, &decoded).unwrap(),
        "private message body"
    );

    let debug = format!("{message:?}");
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains("private message body"));

    let mut trailing = encoded.clone();
    trailing.push(0);
    assert_eq!(
        SealedLocalMessage::decode(&trailing).unwrap_err(),
        LocalMessageError::InvalidEncoding
    );
    assert_eq!(
        SealedLocalMessage::decode(&vec![0; MAX_SEALED_LOCAL_MESSAGE_BYTES + 1]).unwrap_err(),
        LocalMessageError::InvalidEncoding
    );
}

#[test]
fn local_message_tamper_is_rejected() {
    let (device, binding) = fixture(2);
    let mut message =
        seal_local_message(&device, &binding, b"authenticated", &mut FillEntropy(20)).unwrap();
    let mut ciphertext = message.ciphertext.clone().into_inner();
    ciphertext[0] ^= 1;
    message.ciphertext = BoundedBytes::new(ciphertext).unwrap();
    assert_eq!(
        open_local_message(&device, &binding, &message).unwrap_err(),
        LocalMessageError::OpenFailed
    );
}

#[test]
fn local_message_every_metadata_binding_is_authenticated() {
    let (device, binding) = fixture(3);
    let message = seal_local_message(&device, &binding, b"bound", &mut FillEntropy(30)).unwrap();

    let mut wrong_bindings = Vec::new();
    let mut wrong = binding;
    wrong.account_id = AccountId::from_bytes([9; 32]);
    wrong_bindings.push(wrong);
    wrong = binding;
    wrong.device_id = DeviceId::from_bytes([9; 32]);
    wrong_bindings.push(wrong);
    wrong = binding;
    wrong.device_generation += 1;
    wrong_bindings.push(wrong);
    wrong = binding;
    wrong.peer_account_id = AccountId::from_bytes([9; 32]);
    wrong_bindings.push(wrong);
    wrong = binding;
    wrong.direction = LocalMessageDirection::Outgoing;
    wrong_bindings.push(wrong);
    wrong = binding;
    wrong.delivery_id = DeliveryId::from_bytes([9; 16]);
    wrong_bindings.push(wrong);
    wrong = binding;
    wrong.packet_id = PacketId::from_bytes([9; 32]);
    wrong_bindings.push(wrong);
    wrong = binding;
    wrong.created_at_ms += 1;
    wrong_bindings.push(wrong);
    wrong = binding;
    wrong.admitted_at_ms += 1;
    wrong_bindings.push(wrong);
    wrong = binding;
    wrong.archive_seq += 1;
    wrong_bindings.push(wrong);

    for wrong in wrong_bindings {
        assert!(open_local_message(&device, &wrong, &message).is_err());
    }
}

#[test]
fn local_message_invalid_bindings_are_rejected_before_seal_and_open() {
    let (device, binding) = fixture(8);
    let message = seal_local_message(&device, &binding, b"valid", &mut FillEntropy(110)).unwrap();

    let mut invalid_bindings = Vec::new();
    let mut invalid = binding;
    invalid.device_generation = 0;
    invalid_bindings.push(invalid);
    invalid = binding;
    invalid.archive_seq = 0;
    invalid_bindings.push(invalid);
    invalid = binding;
    invalid.created_at_ms = 0;
    invalid_bindings.push(invalid);
    invalid = binding;
    invalid.admitted_at_ms = 0;
    invalid_bindings.push(invalid);
    invalid = binding;
    invalid.peer_account_id = invalid.account_id;
    invalid_bindings.push(invalid);

    for invalid in invalid_bindings {
        assert_eq!(
            seal_local_message(&device, &invalid, b"valid", &mut FillEntropy(120)).unwrap_err(),
            LocalMessageError::InvalidBinding
        );
        assert_eq!(
            open_local_message(&device, &invalid, &message).unwrap_err(),
            LocalMessageError::InvalidBinding
        );
    }
}

#[test]
fn local_message_wrong_device_and_generation_are_rejected() {
    let (device, binding) = fixture(4);
    let message = seal_local_message(&device, &binding, b"local", &mut FillEntropy(40)).unwrap();

    let other = DeviceKeyBundle::generate(1, &mut FillEntropy(70)).unwrap();
    assert_eq!(
        open_local_message(&other, &binding, &message).unwrap_err(),
        LocalMessageError::SelectorMismatch
    );

    let (signing_seed, encryption_secret) = device.secret_parts();
    let next_generation = DeviceKeyBundle::from_secret_parts(
        device.device_id(),
        device.generation() + 1,
        signing_seed,
        encryption_secret,
    )
    .unwrap();
    assert_eq!(
        open_local_message(&next_generation, &binding, &message).unwrap_err(),
        LocalMessageError::SelectorMismatch
    );
}

#[test]
fn local_message_invalid_utf8_is_rejected_before_and_after_sealing() {
    let (device, binding) = fixture(6);
    let invalid = [0xff];
    assert_eq!(
        seal_local_message(&device, &binding, &invalid, &mut FillEntropy(80)).unwrap_err(),
        LocalMessageError::InvalidUtf8
    );

    let message = seal_validated_bytes(&device, &binding, &invalid, &mut FillEntropy(90)).unwrap();
    assert_eq!(
        open_local_message(&device, &binding, &message).unwrap_err(),
        LocalMessageError::InvalidUtf8
    );
}

#[test]
fn local_message_domains_are_not_interchangeable() {
    let (device, binding) = fixture(7);
    let message = seal_local_message(&device, &binding, b"domains", &mut FillEntropy(100)).unwrap();
    let key_aad = binding_aad(KEY_AAD_DOMAIN, &binding);
    let payload_aad = binding_aad(PAYLOAD_AAD_DOMAIN, &binding);

    assert_ne!(KEY_WRAP_INFO_DOMAIN, KEY_AAD_DOMAIN);
    assert_ne!(KEY_WRAP_INFO_DOMAIN, PAYLOAD_AAD_DOMAIN);
    assert_ne!(KEY_AAD_DOMAIN, PAYLOAD_AAD_DOMAIN);
    assert!(
        unwrap_key_with_info(
            device.encryption_key().recipient_secret(),
            message.encapsulated_key.as_bytes(),
            message.wrapped_key.as_bytes(),
            PAYLOAD_AAD_DOMAIN,
            &key_aad,
        )
        .is_err()
    );
    assert!(
        unwrap_key_with_info(
            device.encryption_key().recipient_secret(),
            message.encapsulated_key.as_bytes(),
            message.wrapped_key.as_bytes(),
            KEY_WRAP_INFO_DOMAIN,
            &payload_aad,
        )
        .is_err()
    );
    assert!(
        unwrap_content_key(
            device.encryption_key().recipient_secret(),
            message.encapsulated_key.as_bytes(),
            message.wrapped_key.as_bytes(),
            &key_aad,
        )
        .is_err()
    );

    let content_key = unwrap_key_with_info(
        device.encryption_key().recipient_secret(),
        message.encapsulated_key.as_bytes(),
        message.wrapped_key.as_bytes(),
        KEY_WRAP_INFO_DOMAIN,
        &key_aad,
    )
    .unwrap();
    assert!(
        open_payload(
            &content_key,
            message.nonce.as_bytes(),
            message.ciphertext.as_slice(),
            &key_aad,
        )
        .is_err()
    );
}

/// Test round 1, T29h: a structured body -- not UTF-8 -- round-trips up to
/// the same bound, and a body never opens as text nor text as a body.
#[test]
fn local_message_body_round_trips_and_never_opens_as_text() {
    let (device, binding) = fixture(8);
    let body = [0xff, 0x00, 0x7f, 0x80];
    let sealed = seal_local_message_body(&device, &binding, &body, &mut FillEntropy(110)).unwrap();
    let decoded = SealedLocalMessage::decode(&sealed.encode().unwrap()).unwrap();
    assert_eq!(
        open_local_message_body(&device, &binding, &decoded).unwrap(),
        body
    );
    assert_eq!(
        open_local_message(&device, &binding, &decoded).unwrap_err(),
        LocalMessageError::OpenFailed
    );

    let text = seal_local_message(&device, &binding, b"text", &mut FillEntropy(120)).unwrap();
    assert_eq!(
        open_local_message_body(&device, &binding, &text).unwrap_err(),
        LocalMessageError::OpenFailed
    );

    let maximum = vec![0xff; MAX_LOCAL_MESSAGE_BYTES];
    let sealed =
        seal_local_message_body(&device, &binding, &maximum, &mut FillEntropy(130)).unwrap();
    assert_eq!(
        open_local_message_body(&device, &binding, &sealed)
            .unwrap()
            .len(),
        MAX_LOCAL_MESSAGE_BYTES
    );
    assert_eq!(
        seal_local_message_body(
            &device,
            &binding,
            &vec![0xff; MAX_LOCAL_MESSAGE_BYTES + 1],
            &mut FillEntropy(140),
        )
        .unwrap_err(),
        LocalMessageError::MessageTooLarge
    );
}

fn fixture(marker: u8) -> (DeviceKeyBundle, LocalMessageBinding) {
    let device = DeviceKeyBundle::generate(1, &mut FillEntropy(marker)).unwrap();
    let binding = LocalMessageBinding::new(
        &device,
        AccountId::from_bytes([1; 32]),
        AccountId::from_bytes([2; 32]),
        LocalMessageDirection::Incoming,
        DeliveryId::from_bytes([3; 16]),
        PacketId::from_bytes([4; 32]),
        1_784_153_600_000,
        1_784_153_600_100,
        5,
    );
    (device, binding)
}

struct FillEntropy(u8);

impl EntropySource for FillEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

#[test]
fn text_sealing_and_opening_enforce_only_the_byte_bound() {
    let (device, binding) = fixture(1);
    for (length, valid) in [(4000, true), (4001, true)] {
        let text = "x".repeat(length);
        assert_eq!(
            seal_local_message(&device, &binding, text.as_bytes(), &mut FillEntropy(10)).is_ok(),
            valid
        );
        // A modified writer can encrypt bytes while bypassing the public sealing check.
        let sealed = seal_with_domains(
            &device,
            &binding,
            text.as_bytes(),
            &TEXT_DOMAINS,
            &mut FillEntropy(20),
        )
        .unwrap();
        assert_eq!(
            open_local_message(&device, &binding, &sealed).is_ok(),
            valid
        );
    }
    let too_long = "x".repeat(MAX_LOCAL_MESSAGE_BYTES + 1);
    assert!(matches!(
        seal_local_message(&device, &binding, too_long.as_bytes(), &mut FillEntropy(30)),
        Err(LocalMessageError::MessageTooLarge)
    ));
}
