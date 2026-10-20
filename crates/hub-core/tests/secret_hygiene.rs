use hub_core::wire::{
    AudioAdmissionSecret, CapabilitySecret, FriendSubmissionSecret, PairingConfirmationCiphertext,
    RecoveryCapability, SpaceMailboxIntakeSecret, StreamAdmissionSecret,
};
use zeroize::{Zeroize, ZeroizeOnDrop};

#[test]
fn secret_equality_covers_every_byte_and_zeroization_preserves_wire_encoding() {
    fn drops_zeroized<T: ZeroizeOnDrop>() {}
    macro_rules! check {
        ($secret:ty) => {{
            drops_zeroized::<$secret>();
            let original = <$secret>::from_bytes([0x5a; <$secret>::BYTE_LEN]);
            assert_eq!(original, original.clone());
            for index in 0..<$secret>::BYTE_LEN {
                let mut bytes = *original.as_bytes();
                bytes[index] ^= 1;
                assert_ne!(original, <$secret>::from_bytes(bytes), "byte {index}");
            }
            let encoded = postcard::to_allocvec(&original).unwrap();
            assert_eq!(encoded, vec![0x5a; <$secret>::BYTE_LEN]);
            assert_eq!(postcard::from_bytes::<$secret>(&encoded).unwrap(), original);
            assert_eq!(
                format!("{original:?}"),
                concat!(stringify!($secret), "([REDACTED])")
            );
            let mut cleared = original.clone();
            cleared.zeroize();
            assert_eq!(cleared.as_bytes(), &[0; <$secret>::BYTE_LEN]);
            assert_eq!(original.into_bytes(), [0x5a; <$secret>::BYTE_LEN]);
        }};
    }
    check!(FriendSubmissionSecret);
    check!(CapabilitySecret);
    check!(RecoveryCapability);
    check!(SpaceMailboxIntakeSecret);
    check!(StreamAdmissionSecret);
    check!(AudioAdmissionSecret);
    check!(PairingConfirmationCiphertext);
}
