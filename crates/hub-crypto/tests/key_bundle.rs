//! P-KEY-BUNDLE and P-SPACE-SCALE R-SPACE-1 C: compact key grants, their
//! history key at HPKE sequence 1, key bundle entries, and history links.

use hub_core::{
    channel_epoch_key_grant::{CompactKeyGrantDevice, CompactKeyGrantGroup, KeyGrantor},
    codec::decode_canonical_body,
    ids::{AccountId, ChannelKeyEpochId, ManifestId, RoomChannelId, RoomId, RoomOperationId},
    key_bundle::{KeyBundle, KeyBundleChunk, KeyBundleEntry, KeyBundleIdentity},
    wire::{ContentKeyCiphertext, HpkeEncapsulation},
};
use hub_crypto::{
    ChannelEpochKey, ChannelHistoryKey, CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
    derive_channel_history_key_commitment, open_channel_history_link, open_compact_key_grant,
    seal_channel_history_link, seal_compact_key_grant,
};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

fn grantor(device: &DeviceKeyBundle) -> KeyGrantor {
    KeyGrantor {
        account_id: AccountId::from_bytes([2; 32]),
        device_id: device.device_id(),
        device_generation: device.generation(),
        manifest_id: ManifestId::from_bytes([3; 32]),
    }
}

/// A group holding no device yet, for `target_account`.
fn group(target_account: u8) -> CompactKeyGrantGroup {
    CompactKeyGrantGroup {
        target_account_id: AccountId::from_bytes([target_account; 32]),
        recipient_membership_operation_id: RoomOperationId::from_bytes([6; 32]),
        target_manifest_id: ManifestId::from_bytes([5; 32]),
        devices: Vec::new().try_into().unwrap(),
    }
}

/// `epoch_key` and `history_key` sealed to `target` in `group` as `sealer`'s
/// grant of `epoch_id`.
fn seal(
    group: &CompactKeyGrantGroup,
    epoch_id: ChannelKeyEpochId,
    sealer: &KeyGrantor,
    target: &DeviceKeyBundle,
    epoch_key: &ChannelEpochKey,
    history_key: Option<&ChannelHistoryKey>,
) -> CompactKeyGrantDevice {
    let placeholder = CompactKeyGrantDevice {
        device_id: target.device_id(),
        device_generation: target.generation(),
        hpke_enc: HpkeEncapsulation::from_bytes([1; 32]),
        wrapped_key: ContentKeyCiphertext::from_bytes([1; 48]),
        wrapped_history_key: None,
    };
    let aad = group.aad(
        epoch_id,
        sealer,
        &placeholder,
        target.encryption_key().key_id(),
    );
    seal_compact_key_grant(
        target.encryption_key().public_key(),
        &aad,
        epoch_key,
        history_key,
        &mut PatternEntropy(90),
    )
    .unwrap()
}

#[test]
fn history_key_is_hpke_sequence_one_and_bound_to_the_aad() {
    let sealer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(1)).unwrap();
    let target = DeviceKeyBundle::generate(1, &mut PatternEntropy(2)).unwrap();
    let sealer = grantor(&sealer_device);
    let epoch_id = ChannelKeyEpochId::from_bytes([1; 32]);
    let epoch_key = ChannelEpochKey::generate(&mut PatternEntropy(3)).unwrap();
    let history_key = ChannelHistoryKey::generate(&mut PatternEntropy(4)).unwrap();
    let group = group(4);

    let sealed = seal(
        &group,
        epoch_id,
        &sealer,
        &target,
        &epoch_key,
        Some(&history_key),
    );
    let aad = group.aad(epoch_id, &sealer, &sealed, target.encryption_key().key_id());
    let (opened, opened_history) = open_compact_key_grant(&target, &aad, &sealed).unwrap();
    assert!(opened == epoch_key);
    assert!(opened_history.is_some_and(|opened| opened == history_key));

    // Without a history key, a FROM_GRANT reader's grant opens the key alone.
    let key_only = seal(&group, epoch_id, &sealer, &target, &epoch_key, None);
    let (opened, opened_history) = open_compact_key_grant(&target, &aad, &key_only).unwrap();
    assert!(opened == epoch_key);
    assert!(opened_history.is_none());

    // The history key is the context's second message: in the first slot it
    // does not open.
    let mut swapped = sealed.clone();
    swapped.wrapped_key = sealed.wrapped_history_key.unwrap();
    swapped.wrapped_history_key = Some(sealed.wrapped_key);
    assert!(matches!(
        open_compact_key_grant(&target, &aad, &swapped),
        Err(CryptoError::KeyUnwrapFailed)
    ));

    // Every field of the AAD binds the grant: another epoch, grantor or
    // membership incarnation opens nothing.
    let other_epoch = group.aad(
        ChannelKeyEpochId::from_bytes([9; 32]),
        &sealer,
        &sealed,
        target.encryption_key().key_id(),
    );
    assert!(matches!(
        open_compact_key_grant(&target, &other_epoch, &sealed),
        Err(CryptoError::KeyUnwrapFailed)
    ));
    let mut other_sealer = sealer;
    other_sealer.manifest_id = ManifestId::from_bytes([33; 32]);
    let other_grantor = group.aad(
        epoch_id,
        &other_sealer,
        &sealed,
        target.encryption_key().key_id(),
    );
    assert!(matches!(
        open_compact_key_grant(&target, &other_grantor, &sealed),
        Err(CryptoError::KeyUnwrapFailed)
    ));
    let mut other_group = group.clone();
    other_group.recipient_membership_operation_id = RoomOperationId::from_bytes([7; 32]);
    let other_membership =
        other_group.aad(epoch_id, &sealer, &sealed, target.encryption_key().key_id());
    assert!(matches!(
        open_compact_key_grant(&target, &other_membership, &sealed),
        Err(CryptoError::KeyUnwrapFailed)
    ));
}

#[test]
fn bundle_entry_opens_only_for_its_device_and_epoch() {
    let sealer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
    let sealer = grantor(&sealer_device);
    let epoch_id = ChannelKeyEpochId::from_bytes([11; 32]);
    let epoch_key = ChannelEpochKey::generate(&mut PatternEntropy(12)).unwrap();
    let targets: Vec<DeviceKeyBundle> = (0..3_u8)
        .map(|seed| DeviceKeyBundle::generate(1, &mut PatternEntropy(20 + seed * 10)).unwrap())
        .collect();
    let entries: Vec<KeyBundleEntry> = targets
        .iter()
        .enumerate()
        .map(|(index, target)| {
            let group = group(40 + index as u8);
            KeyBundleEntry {
                target_account_id: group.target_account_id,
                recipient_membership_operation_id: group.recipient_membership_operation_id,
                target_manifest_id: group.target_manifest_id,
                device: seal(&group, epoch_id, &sealer, target, &epoch_key, None),
            }
        })
        .collect();
    let identity = KeyBundleIdentity {
        room_id: RoomId::from_bytes([13; 32]),
        line_id: RoomChannelId::from_bytes([14; 32]),
        epoch_id,
        sealer,
    };
    let bundle = KeyBundle::assemble(identity, entries).unwrap();
    assert_eq!(bundle.header.entry_count, 3);

    let reader = &targets[1];
    let index = bundle.header.chunk_for(reader.device_id()).unwrap();
    let chunk_bytes = &bundle.chunks[index];
    let chunk: KeyBundleChunk = decode_canonical_body(chunk_bytes).unwrap();
    assert!(chunk.matches(&bundle.header, index, chunk_bytes));
    let (group, device) = chunk.entry(reader.device_id()).unwrap();
    let aad = group.aad(
        epoch_id,
        &bundle.header.grantor(),
        device,
        reader.encryption_key().key_id(),
    );
    let (opened, history) = open_compact_key_grant(reader, &aad, device).unwrap();
    assert!(opened == epoch_key);
    assert!(history.is_none());

    // Another reader's entry is not this device's.
    let (other_group, other_device) = chunk.entry(targets[0].device_id()).unwrap();
    let other_aad = other_group.aad(
        epoch_id,
        &bundle.header.grantor(),
        other_device,
        targets[0].encryption_key().key_id(),
    );
    assert!(matches!(
        open_compact_key_grant(reader, &other_aad, other_device),
        Err(CryptoError::SelectorMismatch)
    ));
    // Nor does the entry open under another epoch.
    let moved = group.aad(
        ChannelKeyEpochId::from_bytes([15; 32]),
        &bundle.header.grantor(),
        device,
        reader.encryption_key().key_id(),
    );
    assert!(matches!(
        open_compact_key_grant(reader, &moved, device),
        Err(CryptoError::KeyUnwrapFailed)
    ));
    // A chunk altered in transit no longer matches its header.
    let mut tampered = chunk_bytes.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    assert!(!chunk.matches(&bundle.header, index, &tampered));
}

#[test]
fn history_link_opens_the_previous_epoch_only_with_its_history_key() {
    let epoch_id = ChannelKeyEpochId::from_bytes([21; 32]);
    let history_key = ChannelHistoryKey::try_from_bytes([22; 32]).unwrap();
    let previous_key = ChannelEpochKey::try_from_bytes([23; 32]).unwrap();
    let previous_history = ChannelHistoryKey::try_from_bytes([24; 32]).unwrap();
    let mut entropy = PatternEntropy(27);

    let link = seal_channel_history_link(
        epoch_id,
        &history_key,
        &previous_key,
        Some(&previous_history),
        &mut entropy,
    )
    .unwrap();
    let (opened, opened_history) =
        open_channel_history_link(epoch_id, &history_key, &link).unwrap();
    assert!(opened == previous_key);
    assert!(opened_history.is_some_and(|opened| opened == previous_history));

    // The first epoch of a chain links a predecessor that had no history key.
    let first =
        seal_channel_history_link(epoch_id, &history_key, &previous_key, None, &mut entropy)
            .unwrap();
    let (opened, opened_history) =
        open_channel_history_link(epoch_id, &history_key, &first).unwrap();
    assert!(opened == previous_key);
    assert!(opened_history.is_none());

    let repeated = seal_channel_history_link(
        epoch_id,
        &history_key,
        &previous_key,
        Some(&previous_history),
        &mut entropy,
    )
    .unwrap();
    assert_ne!(link.as_bytes(), repeated.as_bytes());
    assert!(
        open_channel_history_link(epoch_id, &history_key, &repeated)
            .unwrap()
            .0
            == previous_key
    );
    let mut altered = *link.as_bytes();
    altered[0] ^= 1;
    assert!(
        open_channel_history_link(
            epoch_id,
            &history_key,
            &hub_core::wire::ChannelKeyHistoryLink::from_bytes(altered)
        )
        .is_err()
    );
    assert!(
        postcard::from_bytes::<hub_core::wire::ChannelKeyHistoryLink>(&link.as_bytes()[..80])
            .is_err()
    );
    struct NoEntropy;
    impl EntropySource for NoEntropy {
        fn fill(&mut self, _: &mut [u8]) -> Result<(), EntropyError> {
            Err(EntropyError::Unavailable)
        }
    }
    assert!(matches!(
        seal_channel_history_link(epoch_id, &history_key, &previous_key, None, &mut NoEntropy),
        Err(CryptoError::EntropyUnavailable)
    ));
    let other_key = ChannelHistoryKey::try_from_bytes([25; 32]).unwrap();
    assert!(open_channel_history_link(epoch_id, &other_key, &link).is_err());
    let other_epoch = ChannelKeyEpochId::from_bytes([26; 32]);
    assert!(open_channel_history_link(other_epoch, &history_key, &link).is_err());
}

#[test]
fn history_key_commitment_matches_its_vector_and_binds_epoch_and_key() {
    let epoch_id = ChannelKeyEpochId::from_bytes([7; 32]);
    let key = ChannelHistoryKey::try_from_bytes([9; 32]).unwrap();
    let commitment = derive_channel_history_key_commitment(epoch_id, &key);
    let hex: String = commitment
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(
        hex,
        "2cb7eb8c43e0d89e4944586eac036b854c74dcf0ac8d613545abf29531d6e66a"
    );
    let other_key = ChannelHistoryKey::try_from_bytes([10; 32]).unwrap();
    assert_ne!(
        derive_channel_history_key_commitment(epoch_id, &other_key),
        commitment
    );
    assert_ne!(
        derive_channel_history_key_commitment(ChannelKeyEpochId::from_bytes([8; 32]), &key),
        commitment
    );
}
