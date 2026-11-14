use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    push::{PushEnvironment, PushPlatform, PushRegistrationPlain, PushRegistrationPlainExt},
    wire::WireVersion,
};

const GOLDEN: &str = include_str!("../../../testdata/wire-v1/push-registration-plain.hex");

fn plain() -> PushRegistrationPlain {
    PushRegistrationPlain {
        version: WireVersion::new(),
        platform: PushPlatform::FCM,
        environment: PushEnvironment::PRODUCTION,
        token: BoundedBytes::new(vec![0x41; 16]).unwrap(),
        voip_token: None,
        created_at_ms: 0x0102_0304_0506_0708,
        ext: PushRegistrationPlainExt::default(),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn checked_in_push_registration_plain_is_exact() {
    assert_eq!(
        hex(&encode_canonical_body(&plain()).unwrap()),
        GOLDEN.trim()
    );
}

#[test]
#[ignore = "manual push registration fixture regeneration"]
fn print_push_registration_plain() {
    println!("{}", hex(&encode_canonical_body(&plain()).unwrap()));
}
