use hub_core::{
    bounded::{BoundedString, BoundedVec},
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body, encode_canonical_body},
    room_scoped_control::RoomScopedControlAction,
    space_infrastructure::RoomSpaceInfrastructureSetAction,
    wire::WireVersion,
};
fn pin(urls: &[&str]) -> Option<RoomSpaceInfrastructureSetAction> {
    let relays = urls
        .iter()
        .map(|s| BoundedString::new((*s).to_owned()).ok())
        .collect::<Option<Vec<_>>>()?;
    Some(RoomSpaceInfrastructureSetAction {
        version: WireVersion::new(),
        relays: BoundedVec::new(relays).ok()?,
        ext: Default::default(),
    })
}
#[test]
fn pins_are_bounded_public_https_and_preserve_user_text() {
    for urls in [
        vec![],
        vec!["https://Relay.Example"],
        vec!["https://örnek.example"],
        vec![
            "https://a.example/",
            "https://b.example/",
            "https://c.example/",
        ],
    ] {
        assert!(pin(&urls).unwrap().validate_shape().is_ok());
    }
    assert_eq!(
        pin(&["https://Relay.Example"]).unwrap().relays.as_slice()[0].as_str(),
        "https://Relay.Example"
    );
    assert!(pin(&["https://a/", "https://b/", "https://c/", "https://d/"]).is_none());
    for url in [
        "http://relay.example/",
        "https://localhost/",
        "https://localhost./",
        "https://127.0.0.1/",
        "https://127.1/",
        "https://10.0.0.1/",
        "https://172.16.0.1/",
        "https://192.168.1.1/",
        "https://169.254.1.1/",
        "https://[::1]/",
        "https://[::ffff:127.0.0.1]/",
        "https://[fc00::1]/",
        "https://[fe80::1]/",
        "https://user:password@relay.example/",
        "https://@relay.example/",
        "https://relay.example/path",
        "https://relay.example/?x=1",
        "https://relay.example/#part",
        " https://relay.example/",
        "https://relay.example/ ",
        "https://re\nlay.example/",
    ] {
        assert!(pin(&[url]).unwrap().validate_shape().is_err(), "{url}");
    }
    assert!(pin(&[&format!("https://{}/", "x".repeat(512))]).is_none());
    assert!(
        pin(&["https://Relay.Example", "https://relay.example/"])
            .unwrap()
            .validate_shape()
            .is_err()
    );
}
#[test]
fn clear_kind_and_unknown_region_fields_round_trip() {
    let clear = pin(&[]).unwrap();
    let encoded = encode_canonical_body(&clear).unwrap();
    assert_eq!(encoded, [1, 0]);
    for field in [2, 3] {
        let bytes = [encoded.as_slice(), &[3, field, 1, 0xa5]].concat();
        let decoded = decode_canonical_body::<RoomSpaceInfrastructureSetAction>(&bytes);
        if field == 2 {
            assert_eq!(encode_canonical_body(&decoded.unwrap()).unwrap(), bytes);
        } else {
            assert!(matches!(
                decoded,
                Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
            ));
        }
    }
    let action = RoomScopedControlAction::space_infrastructure_set(&clear).unwrap();
    assert_eq!(action.kind.code(), 50);
    assert_eq!(
        decode_canonical_body::<RoomScopedControlAction>(&encode_canonical_body(&action).unwrap())
            .unwrap(),
        action
    );
    let entries = postcard::to_allocvec(&(2_u16, vec![0xa5_u8; 251])).unwrap();
    let region = postcard::to_allocvec(&entries).unwrap();
    assert_eq!(region.len(), hub_core::limits::SMALL_EXTENSION_BYTES);
    let full = [encoded.as_slice(), region.as_slice()].concat();
    let value = decode_canonical_body::<RoomSpaceInfrastructureSetAction>(&full).unwrap();
    assert_eq!(encode_canonical_body(&value).unwrap(), full);
    RoomScopedControlAction::space_infrastructure_set(&value).unwrap();
    let entries = postcard::to_allocvec(&(2_u16, vec![0xa5_u8; 252])).unwrap();
    let over = [encoded, postcard::to_allocvec(&entries).unwrap()].concat();
    assert!(matches!(
        decode_canonical_body::<RoomSpaceInfrastructureSetAction>(&over),
        Err(CanonicalWireError::ExtensionTooLarge { .. })
    ));
}
