#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use data_encoding::HEXLOWER;
use hub_core::{
    device_catalog::{CatalogRequestUnsigned, PeerGovernanceSummaries, derive_catalog_request_id},
    ids::{AccountId, DeliveryId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId, PacketId},
    manifest_authority::derive_receipt_authority_subject_id,
    peer_governance_exchange::{
        PeerGovernanceRequestUnsigned, PeerGovernanceTargets, derive_peer_governance_request_id,
    },
    receipt::{Receipt, ReceiptUnsigned},
    wire::{
        CatalogRequestNonce, Ed25519Signature, PeerGovernanceRequestNonce, ReceiptStatus,
        WireVersion,
    },
};

const RECEIPT_PREIMAGE: &str = concat!(
    "01010101010101010101010101010101010102",
    "0303030303030303030303030303030303030303030303030303030303030303",
    "0404040404040404040404040404040404040404040404040404040404040404",
    "0505050505050505050505050505050505050505050505050505050505050505",
    "0606060606060606060606060606060606060606060606060606060606060606",
    "07",
    "0808080808080808080808080808080808080808080808080808080808080808",
    "09010a",
    "0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b",
    "0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b",
    "0b0b0b0b0b0b"
);
const RECEIPT_SUBJECT_ID: &str = "9cbb5ca7d20ea5a042a0dc35f415b94f96c32dc1a732939632b2a37eb775b957";
const RECEIPT_WRONG_DOMAIN_ID: &str =
    "2db5f464a565b7b7a206e47086f1a981782c2722216d50c2cb63893db6d06b31";

const CATALOG_PREIMAGE: &str = concat!(
    "01",
    "2121212121212121212121212121212121212121212121212121212121212121",
    "2222222222222222222222222222222222222222222222222222222222222222",
    "02",
    "2323232323232323232323232323232323232323232323232323232323232323",
    "2424242424242424242424242424242424242424242424242424242424242424",
    "2525252525252525252525252525252525252525252525252525252525252525",
    "2626262626262626262626262626262626262626262626262626262626262626",
    "0005"
);
const CATALOG_REQUEST_ID: &str = "a29701a2ecac17b663366ae221d1da4b65212d2b3a46c2e23c3c17a48176ea10";
const CATALOG_WRONG_DOMAIN_ID: &str =
    "3bd35c225dac463e65eb70766bb70f838472f4dc7c2cf872b06f37263932c684";

const PEER_GOVERNANCE_PREIMAGE: &str = concat!(
    "01",
    "3131313131313131313131313131313131313131313131313131313131313131",
    "3232323232323232323232323232323232323232323232323232323232323232",
    "3333333333333333333333333333333333333333333333333333333333333333",
    "01",
    "3434343434343434343434343434343434343434343434343434343434343434",
    "3535353535353535353535353535353535353535353535353535353535353535",
    "03",
    "3636363636363636363636363636363636363636363636363636363636363636",
    "3737373737373737373737373737373737373737373737373737373737373737",
    "3838383838383838383838383838383838383838383838383838383838383838",
    "3939393939393939393939393939393939393939393939393939393939393939",
    "07"
);
const PEER_GOVERNANCE_REQUEST_ID: &str =
    "5a6987f4e75a38cd251f7cac9d29992c71b093b20bbec0447531728396c3daa9";
const PEER_GOVERNANCE_WRONG_DOMAIN_ID: &str =
    "061d87c6667a58039679d013ec680a46407222d52032fcb0dbf9b2c25e58ca5f";

#[test]
fn receipt_authority_subject_has_exact_preimage_id_and_wrong_domain_vector() {
    let receipt = Receipt {
        version: WireVersion::new(),
        unsigned: ReceiptUnsigned {
            version: WireVersion::new(),
            delivery_id: DeliveryId::from_bytes([1; 16]),
            delivery_revision: 2,
            packet_id: PacketId::from_bytes([3; 32]),
            sender_account: AccountId::from_bytes([4; 32]),
            receiver_account: AccountId::from_bytes([5; 32]),
            receiving_device: DeviceId::from_bytes([6; 32]),
            receiving_device_generation: 7,
            recipient_manifest_id: ManifestId::from_bytes([8; 32]),
            receipt_seq: 9,
            status: ReceiptStatus::RECEIVED,
            received_at_ms: 10,
            ext: Default::default(),
        },
        device_signature: Ed25519Signature::from_bytes([11; 64]),
    };

    let preimage = encode_canonical_body(&receipt).unwrap();
    assert_eq!(receipt.device_signature.as_bytes().len(), 64);
    assert_eq!(preimage.len(), 247);
    assert_exact_hex(&preimage, RECEIPT_PREIMAGE);
    assert_exact_hex(
        derive_receipt_authority_subject_id(&receipt)
            .unwrap()
            .as_bytes(),
        RECEIPT_SUBJECT_ID,
    );
    assert_wrong_domain(
        &preimage,
        "hub.device-catalog-request-id.v1",
        RECEIPT_WRONG_DOMAIN_ID,
        RECEIPT_SUBJECT_ID,
    );
}

#[test]
fn catalog_authority_subject_has_exact_preimage_id_and_wrong_domain_vector() {
    let unsigned = CatalogRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([0x21; 32]),
        requester_device_id: DeviceId::from_bytes([0x22; 32]),
        requester_device_generation: 2,
        requester_manifest_id: ManifestId::from_bytes([0x23; 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes([0x24; 32]),
        responder_endpoint_id: IrohEndpointId::from_bytes([0x25; 32]),
        request_nonce: CatalogRequestNonce::from_bytes([0x26; 32]),
        peer_governance_summaries: PeerGovernanceSummaries::new(Vec::new()).unwrap(),
        limit: 5,
    };

    let preimage = encode_canonical_body(&unsigned).unwrap();
    assert_exact_hex(&preimage, CATALOG_PREIMAGE);
    assert_exact_hex(
        derive_catalog_request_id(&unsigned).unwrap().as_bytes(),
        CATALOG_REQUEST_ID,
    );
    assert_wrong_domain(
        &preimage,
        "hub.peer-governance-request-id.v1",
        CATALOG_WRONG_DOMAIN_ID,
        CATALOG_REQUEST_ID,
    );
}

#[test]
fn peer_governance_authority_subject_has_exact_preimage_id_and_wrong_domain_vector() {
    let unsigned = PeerGovernanceRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        local_account: AccountId::from_bytes([0x31; 32]),
        peer_account: AccountId::from_bytes([0x32; 32]),
        target_manifest_id: ManifestId::from_bytes([0x33; 32]),
        target_governance_op_ids: PeerGovernanceTargets::new(vec![GovernanceOpId::from_bytes(
            [0x34; 32],
        )])
        .unwrap(),
        requester_device_id: DeviceId::from_bytes([0x35; 32]),
        requester_device_generation: 3,
        requester_manifest_id: ManifestId::from_bytes([0x36; 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes([0x37; 32]),
        responder_endpoint_id: IrohEndpointId::from_bytes([0x38; 32]),
        request_nonce: PeerGovernanceRequestNonce::from_bytes([0x39; 32]),
        limit: 7,
    };

    let preimage = encode_canonical_body(&unsigned).unwrap();
    assert_exact_hex(&preimage, PEER_GOVERNANCE_PREIMAGE);
    assert_exact_hex(
        derive_peer_governance_request_id(&unsigned)
            .unwrap()
            .as_bytes(),
        PEER_GOVERNANCE_REQUEST_ID,
    );
    assert_wrong_domain(
        &preimage,
        "hub.receipt-authority-subject-id.v1",
        PEER_GOVERNANCE_WRONG_DOMAIN_ID,
        PEER_GOVERNANCE_REQUEST_ID,
    );
}

fn assert_exact_hex(actual: &[u8], expected_hex: &str) {
    assert_eq!(HEXLOWER.encode(actual), expected_hex);
}

fn assert_wrong_domain(
    preimage: &[u8],
    wrong_domain: &str,
    expected_wrong_id: &str,
    correct_id: &str,
) {
    let wrong_id = blake3::derive_key(wrong_domain, preimage);
    assert_exact_hex(&wrong_id, expected_wrong_id);
    assert_ne!(expected_wrong_id, correct_id);
}
