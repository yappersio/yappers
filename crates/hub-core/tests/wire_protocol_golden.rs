use std::{collections::BTreeMap, fmt::Write as _};

use hub_core::{frame::FrameHeader, limits::RECEIPT_CARRIER_BODY_BYTES, message::MessageType};

const GOLDEN: &str = include_str!("../../../testdata/wire-protocol/golden-vectors.txt");

#[test]
fn checked_in_header_vectors_are_exact() {
    let expected = parse_vectors(GOLDEN);
    let actual = header_vectors();
    assert_eq!(expected.len(), actual.len());
    for (name, bytes) in actual {
        assert_eq!(expected.get(name.as_str()).unwrap(), &bytes);
    }
}

#[test]
#[ignore = "manual wire protocol header fixture regeneration"]
fn print_wire_protocol_header_vectors() {
    let mut output = String::from("# Hub wire protocol frame header vectors.\n");
    for (name, bytes) in header_vectors() {
        write!(output, "{name}=").unwrap();
        for byte in bytes {
            write!(output, "{byte:02x}").unwrap();
        }
        output.push('\n');
    }
    if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, output).unwrap();
    } else {
        print!("{output}");
    }
}

fn header_vectors() -> Vec<(String, Vec<u8>)> {
    let types = [
        MessageType::RootGovernance,
        MessageType::DeviceOperation,
        MessageType::DeviceRoute,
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
        MessageType::ArtifactAuthority,
    ];
    let mut vectors = Vec::with_capacity(types.len() + 1);
    for message_type in types {
        let name = format!("empty-header-{:04x}", message_type.code());
        vectors.push((
            name,
            FrameHeader::new(message_type, 0).unwrap().encode().to_vec(),
        ));
    }
    vectors.push((
        "receipt-max-header".to_owned(),
        FrameHeader::new(MessageType::Receipt, RECEIPT_CARRIER_BODY_BYTES)
            .unwrap()
            .encode()
            .to_vec(),
    ));
    vectors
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
