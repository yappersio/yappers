use hub_core::codec::{CanonicalBody, CanonicalWireError, decode_canonical_body};

pub(crate) fn decode_like<T: CanonicalBody>(_: &T, bytes: &[u8]) -> Result<T, CanonicalWireError> {
    decode_canonical_body(bytes)
}

macro_rules! check {
    ($value:expr, $id:ident, $derive:path) => {{
        use hub_core::codec::{CanonicalWireError, UnknownPart};
        let mut value = $value;
        let original_id = value.$id;
        let empty = hub_core::codec::encode_canonical_body(&value).unwrap();
        let prefix = postcard::to_allocvec(&(value.version, original_id)).unwrap();
        let body = hub_core::codec::encode_canonical_body(&value.id_body).unwrap();
        assert_eq!(empty, [prefix, body].concat());
        for field in [2, 3] {
            value.id_body.ext =
                postcard::from_bytes(&$crate::region_growth::region(field, 1)).unwrap();
            let changed = $derive(&value.id_body).unwrap();
            assert_ne!(changed, original_id);
            assert!(matches!(
                hub_core::codec::encode_canonical_body(&value),
                Err(CanonicalWireError::InvalidShape { .. })
            ));
            value.$id = changed;
            let encoded = hub_core::codec::encode_canonical_body(&value).unwrap();
            let read = $crate::forward_region::decode_like(&value, &encoded);
            if field == 2 {
                let decoded = read.unwrap();
                assert_eq!(decoded.$id, changed);
                assert_eq!(
                    hub_core::codec::encode_canonical_body(&decoded).unwrap(),
                    encoded
                );
            } else {
                assert!(matches!(
                    read,
                    Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
                ));
            }
        }
    }};
}
pub(crate) use check;
