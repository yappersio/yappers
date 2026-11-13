use super::super::admission::prepare_direct_message;
use super::*;
use hub_core::direct_message::{DIRECT_MESSAGE_EDIT_CONTENT_TYPE, DirectMessageEdit};

#[test]
fn modified_peer_text_reply_caption_and_edit_admission_enforces_four_thousand_scalars() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(1);
    let account = test_account(1);
    let peer = test_account(2);
    for (n, expected) in [(4_000, true), (4_001, false)] {
        // Both ASCII and multibyte letters exercise characters independently of bytes.
        for character in ['x', 'ş'] {
            let text = character.to_string().repeat(n);
            for (kind, bytes) in [
                (
                    DIRECT_MESSAGE_CONTENT_TYPE,
                    unchecked_plaintext(&DirectMessage {
                        version: WireVersion::new(),
                        reply_to: None,
                        text: DirectMessageText::new(text.clone()).unwrap(),
                        ext: Default::default(),
                    })
                    .unwrap(),
                ),
                (
                    DIRECT_MESSAGE_CONTENT_TYPE,
                    reply_body(DeliveryId::from_bytes([99; 16]), &text),
                ),
                (
                    DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
                    attachments_body(None, &text, 3),
                ),
                (
                    DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
                    unchecked_plaintext(&DirectMessageEdit {
                        version: WireVersion::new(),
                        target: DeliveryId::from_bytes([99; 16]),
                        text: DirectMessageText::new(text.clone()).unwrap(),
                        ext: Default::default(),
                    })
                    .unwrap(),
                ),
            ] {
                let mut packet =
                    envelope(&device, account, peer, LocalMessageDirection::Incoming, 2);
                packet.content_type = ContentType::new(kind.to_owned()).unwrap();
                refresh_packet_id(&mut packet);
                let result = prepare_direct_message(
                    &store,
                    &device,
                    account,
                    LocalMessageDirection::Incoming,
                    &packet,
                    &bytes,
                    1_000,
                    &mut TestEntropy(50),
                );
                assert_eq!(result.is_ok(), expected, "{kind}, {n} chars, {character}");
                if !expected {
                    assert!(matches!(
                        result,
                        Err(MessageArchiveStoreError::InvalidPlaintext)
                    ));
                }
            }
        }
    }
}
