use hub_core::{
    bot_add::{BOT_ADD_ROOM_INVITE_BYTES, BotAddMode, BotAddRequest, BotAddRequestUnsigned},
    bounded::BoundedString,
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomId},
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource, verify_bot_add_request_signature};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

fn request(device: &DeviceKeyBundle, invite_chars: usize) -> BotAddRequest {
    device
        .sign_bot_add_request(BotAddRequestUnsigned {
            version: WireVersion::new(),
            request_id: [1; 16],
            bot: AccountId::from_bytes([2; 32]),
            requester: AccountId::from_bytes([3; 32]),
            requester_device_id: device.device_id(),
            requester_device_generation: device.generation(),
            requester_public_key: device.signing_key().public_key(),
            room_id: RoomId::from_bytes([4; 32]),
            invite: BoundedString::new("y".repeat(invite_chars)).unwrap(),
            mode: BotAddMode::Standard,
            code: BoundedString::new("ABCDE-FGHJK".to_owned()).unwrap(),
            issued_at_ms: 1_795_000_000_000,
            ext: OpaqueExtensions::default(),
        })
        .unwrap()
}

/// The request the bot reads off the wire verifies as the app signed it,
/// at every invite length a real link can have.
#[test]
fn a_bot_add_request_verifies_after_the_wire() {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
    for chars in [100, 1_000, 3_000, 6_000, BOT_ADD_ROOM_INVITE_BYTES] {
        let signed = request(&device, chars);
        let key = signed.unsigned.requester_public_key;
        assert!(
            verify_bot_add_request_signature(key, &signed).is_ok(),
            "as signed, {chars}"
        );
        let wire = encode_canonical_body(&signed).unwrap();
        let read = decode_canonical_body::<BotAddRequest>(&wire).unwrap();
        assert_eq!(read, signed, "{chars}");
        assert!(
            verify_bot_add_request_signature(key, &read).is_ok(),
            "after the wire, {chars}"
        );
    }
}
