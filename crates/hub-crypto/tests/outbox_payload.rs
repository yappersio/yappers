use hub_core::{
    ids::{AccountId, DeliveryId},
    limits::INLINE_PLAINTEXT_PAYLOAD_BYTES,
};
use hub_crypto::{
    DeviceKeyBundle, EntropyError, EntropySource, OutboxPayloadError, SealedOutboxPayload,
    open_outbox_payload, seal_outbox_payload,
};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        for byte in destination {
            *byte = self.0;
            self.0 = self.0.wrapping_add(1);
        }
        Ok(())
    }
}

struct DeviceEntropy {
    values: [[u8; 32]; 3],
    next: usize,
}

impl EntropySource for DeviceEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.copy_from_slice(&self.values[self.next]);
        self.next += 1;
        Ok(())
    }
}

fn make_device(generation: u32, marker: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(generation, &mut PatternEntropy(marker)).unwrap()
}

fn make_device_with_shared_key(generation: u32, device_marker: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        generation,
        &mut DeviceEntropy {
            values: [[device_marker; 32], [50; 32], [60; 32]],
            next: 0,
        },
    )
    .unwrap()
}

#[test]
fn sealed_outbox_payload_round_trips_through_durable_bytes() {
    let device = make_device(3, 1);
    let account_id = AccountId::from_bytes([7; 32]);
    let delivery_id = DeliveryId::from_bytes([9; 16]);
    let plaintext = b"pending durable payload";
    let sealed = seal_outbox_payload(
        &device,
        account_id,
        delivery_id,
        plaintext,
        &mut PatternEntropy(80),
    )
    .unwrap();

    let encoded = sealed.encode().unwrap();
    let decoded = SealedOutboxPayload::decode(&encoded).unwrap();
    assert_eq!(decoded, sealed);
    let resealed = seal_outbox_payload(
        &device,
        account_id,
        DeliveryId::from_bytes([10; 16]),
        plaintext,
        &mut PatternEntropy(81),
    )
    .unwrap();
    assert_ne!(
        decoded.plaintext_commitment(),
        resealed.plaintext_commitment()
    );
    assert_eq!(
        open_outbox_payload(&device, account_id, delivery_id, &decoded).unwrap(),
        plaintext
    );
    let debug = format!("{decoded:?}");
    assert!(!debug.contains("pending durable payload"));
    assert!(debug.contains("[REDACTED]"));
}

#[test]
fn wrong_device_or_binding_cannot_open_payload() {
    let device = make_device_with_shared_key(3, 1);
    let wrong_device_id = make_device_with_shared_key(3, 2);
    let wrong_generation = make_device_with_shared_key(4, 1);
    let account_id = AccountId::from_bytes([7; 32]);
    let delivery_id = DeliveryId::from_bytes([9; 16]);
    let sealed = seal_outbox_payload(
        &device,
        account_id,
        delivery_id,
        b"bound",
        &mut PatternEntropy(80),
    )
    .unwrap();

    assert_eq!(
        device.encryption_key().public_key(),
        wrong_device_id.encryption_key().public_key()
    );
    assert_eq!(
        open_outbox_payload(&wrong_device_id, account_id, delivery_id, &sealed),
        Err(OutboxPayloadError::OpenFailed)
    );
    assert_eq!(
        open_outbox_payload(&wrong_generation, account_id, delivery_id, &sealed),
        Err(OutboxPayloadError::OpenFailed)
    );
    assert_eq!(
        open_outbox_payload(
            &device,
            AccountId::from_bytes([8; 32]),
            delivery_id,
            &sealed,
        ),
        Err(OutboxPayloadError::OpenFailed)
    );
    assert_eq!(
        open_outbox_payload(
            &device,
            account_id,
            DeliveryId::from_bytes([10; 16]),
            &sealed,
        ),
        Err(OutboxPayloadError::OpenFailed)
    );
}

#[test]
fn tampered_plaintext_commitment_cannot_open() {
    let device = make_device(1, 1);
    let account_id = AccountId::from_bytes([7; 32]);
    let delivery_id = DeliveryId::from_bytes([9; 16]);
    let sealed = seal_outbox_payload(
        &device,
        account_id,
        delivery_id,
        b"commitment-bound",
        &mut PatternEntropy(80),
    )
    .unwrap();
    let commitment = *sealed.plaintext_commitment();
    let mut encoded = sealed.encode().unwrap();
    let commitment_offset = encoded
        .windows(commitment.len())
        .position(|window| window == commitment)
        .expect("durable encoding contains plaintext commitment");
    encoded[commitment_offset] ^= 1;
    let tampered = SealedOutboxPayload::decode(&encoded).unwrap();

    assert_ne!(tampered.plaintext_commitment(), &commitment);
    assert_eq!(
        open_outbox_payload(&device, account_id, delivery_id, &tampered),
        Err(OutboxPayloadError::OpenFailed)
    );
}

#[test]
fn tampered_durable_payload_cannot_open() {
    let device = make_device(1, 1);
    let account_id = AccountId::from_bytes([7; 32]);
    let delivery_id = DeliveryId::from_bytes([9; 16]);
    let sealed = seal_outbox_payload(
        &device,
        account_id,
        delivery_id,
        b"authentic",
        &mut PatternEntropy(80),
    )
    .unwrap();
    let mut encoded = sealed.encode().unwrap();
    *encoded.last_mut().unwrap() ^= 1;
    let tampered = SealedOutboxPayload::decode(&encoded).unwrap();

    assert_eq!(
        open_outbox_payload(&device, account_id, delivery_id, &tampered),
        Err(OutboxPayloadError::OpenFailed)
    );
}

#[test]
fn inline_payload_limit_round_trips_through_durable_bytes() {
    let device = make_device(1, 1);
    let account_id = AccountId::from_bytes([7; 32]);
    let delivery_id = DeliveryId::from_bytes([9; 16]);
    let exact = vec![0; INLINE_PLAINTEXT_PAYLOAD_BYTES];
    let sealed = seal_outbox_payload(
        &device,
        account_id,
        delivery_id,
        &exact,
        &mut PatternEntropy(80),
    )
    .unwrap();
    let encoded = sealed.encode().unwrap();
    assert!(encoded.len() <= hub_crypto::MAX_SEALED_OUTBOX_PAYLOAD_BYTES);
    let decoded = SealedOutboxPayload::decode(&encoded).unwrap();
    assert_eq!(
        open_outbox_payload(&device, account_id, delivery_id, &decoded).unwrap(),
        exact
    );

    let oversized = vec![0; INLINE_PLAINTEXT_PAYLOAD_BYTES + 1];
    assert_eq!(
        seal_outbox_payload(
            &device,
            account_id,
            delivery_id,
            &oversized,
            &mut PatternEntropy(120),
        ),
        Err(OutboxPayloadError::PayloadTooLarge)
    );
}

#[test]
fn decoder_rejects_pre_commitment_record_magic() {
    let device = make_device(1, 1);
    let sealed = seal_outbox_payload(
        &device,
        AccountId::from_bytes([7; 32]),
        DeliveryId::from_bytes([9; 16]),
        b"current-only",
        &mut PatternEntropy(80),
    )
    .unwrap();
    let mut encoded = sealed.encode().unwrap();
    encoded[..8].copy_from_slice(b"HUBOUT\0\0");

    assert_eq!(
        SealedOutboxPayload::decode(&encoded),
        Err(OutboxPayloadError::InvalidEncoding)
    );
}

#[test]
fn durable_decoder_rejects_trailing_and_oversized_bytes() {
    let device = make_device(1, 1);
    let sealed = seal_outbox_payload(
        &device,
        AccountId::from_bytes([7; 32]),
        DeliveryId::from_bytes([9; 16]),
        b"bounded",
        &mut PatternEntropy(80),
    )
    .unwrap();
    let mut trailing = sealed.encode().unwrap();
    trailing.push(0);
    assert_eq!(
        SealedOutboxPayload::decode(&trailing),
        Err(OutboxPayloadError::InvalidEncoding)
    );

    let oversized = vec![0; hub_crypto::MAX_SEALED_OUTBOX_PAYLOAD_BYTES + 1];
    assert_eq!(
        SealedOutboxPayload::decode(&oversized),
        Err(OutboxPayloadError::InvalidEncoding)
    );
}
