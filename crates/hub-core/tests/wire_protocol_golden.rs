use std::collections::BTreeMap;

use hub_core::{frame::FrameHeader, limits::RECEIPT_CARRIER_BODY_BYTES, message::MessageType};

const GOLDEN: &str = include_str!("../../../testdata/wire-protocol/golden-vectors.txt");

#[test]
fn checked_in_header_vectors_are_exact() {
    let expected = parse_vectors(GOLDEN);
    let types = [
        MessageType::RootGovernance,
        MessageType::DeviceOperation,
        MessageType::TransportBinding,
        MessageType::DeviceManifest,
        MessageType::HubCard,
        MessageType::FriendRequest,
        MessageType::FriendDecision,
        MessageType::Packet,
        MessageType::Receipt,
        MessageType::DeviceSync,
        MessageType::Pairing,
        MessageType::MailboxCommand,
        MessageType::DeviceCatalog,
        MessageType::PeerGovernance,
        MessageType::ManifestRefresh,
        MessageType::Room,
        MessageType::RoomSession,
        MessageType::RoomLive,
        MessageType::RoomSync,
        MessageType::RoomBootstrap,
        MessageType::Content,
        MessageType::ByteStream,
    ];
    assert_eq!(expected.len(), types.len() + 1);
    for message_type in types {
        let name = format!("empty-header-{:04x}", message_type.code());
        assert_eq!(
            expected.get(name.as_str()).unwrap(),
            &FrameHeader::new(message_type, 0).unwrap().encode()
        );
    }
    assert_eq!(
        expected.get("receipt-max-header").unwrap(),
        &FrameHeader::new(MessageType::Receipt, RECEIPT_CARRIER_BODY_BYTES)
            .unwrap()
            .encode()
    );
}

fn parse_vectors(input: &str) -> BTreeMap<&str, Vec<u8>> {
    input
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (name, hex) = line.split_once('=').expect("NAME=HEX");
            let bytes = (0..hex.len())
                .step_by(2)
                .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
                .collect();
            (name, bytes)
        })
        .collect()
}
