use hub_core::{
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
    wire::{ActivityDirection, ContentType, PacketKind},
};
use hub_store::{OutboxStoreError, PacketActivityRecord, StoreError};

use super::project_rows;
use crate::{NetworkActivityError, NetworkActivityState};

const OWNER: AccountId = AccountId::from_bytes([1; 32]);

fn record(marker: u8, direction: ActivityDirection) -> PacketActivityRecord {
    PacketActivityRecord {
        account_id: OWNER,
        direction,
        author_device_id: DeviceId::from_bytes([marker; 32]),
        author_device_generation: 1,
        peer_account: AccountId::from_bytes([9; 32]),
        delivery_id: DeliveryId::from_bytes([marker; 16]),
        packet_id: PacketId::from_bytes([marker; 32]),
        delivery_revision: 0,
        packet_kind: PacketKind::GENERIC,
        content_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
        byte_count: 100,
        created_at_ms: 100,
    }
}

/// #33: before, one row's error failed the whole page (`collect()` into one `Result`).
#[test]
fn one_unprojectable_row_never_fails_the_page() {
    let records = [
        record(1, ActivityDirection::SENT),
        record(2, ActivityDirection::RECEIVED),
        record(3, ActivityDirection::RECEIVED),
        record(4, ActivityDirection::SENT),
    ];
    let items = project_rows(OWNER, &records, |record| {
        match record.packet_id.as_bytes()[0] {
            2 => Err(NetworkActivityError::InvalidReceiptEvidence),
            3 => Err(NetworkActivityError::ReceiptManifestUnavailable),
            4 => Err(NetworkActivityError::InconsistentOutbox),
            _ => Ok(None),
        }
    })
    .unwrap();
    // A row without a checkable receipt shows as "details unavailable"; a contradicting
    // outbox row is left out; the healthy row is untouched.
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].state, NetworkActivityState::Sent);
    assert_eq!(items[1].state, NetworkActivityState::Unavailable);
    assert_eq!(items[2].state, NetworkActivityState::Unavailable);
    // A row of another account is left out too.
    let mut foreign = record(5, ActivityDirection::SENT);
    foreign.account_id = AccountId::from_bytes([7; 32]);
    assert!(
        project_rows(OWNER, &[foreign], |_| Ok(None))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_store_failure_still_fails_the_page() {
    let records = [record(1, ActivityDirection::SENT)];
    let result = project_rows(OWNER, &records, |_| {
        Err(NetworkActivityError::Outbox(OutboxStoreError::Store(
            StoreError::Corrupt("test"),
        )))
    });
    assert!(matches!(result, Err(NetworkActivityError::Outbox(_))));
}
