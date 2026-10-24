use hub_core::bounded::{BoundedBytes, BoundedString, BoundedVec, LimitError, check_characters};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::{Deserialize, Deserializer};

#[test]
fn bounded_bytes_enforces_minus_one_exact_and_plus_one() {
    let minus_one = BoundedBytes::<2>::new(vec![1]).unwrap();
    assert_eq!(minus_one.len(), 1);
    assert!(!minus_one.is_empty());
    assert_eq!(minus_one.as_slice(), &[1]);

    let exact = BoundedBytes::<2>::try_from(vec![1, 2]).unwrap();
    assert_eq!(exact.as_ref(), &[1, 2]);
    assert_eq!(exact.into_inner(), vec![1, 2]);

    assert_eq!(
        BoundedBytes::<2>::new(vec![1, 2, 3]),
        Err(LimitError::Bytes {
            actual: 3,
            limit: 2
        })
    );
}

#[test]
fn message_characters_count_code_points_not_bytes() {
    let limit = hub_core::limits::MESSAGE_TEXT_CHARS;
    assert_eq!(limit, 4_000);
    assert!(check_characters(&"\u{15f}".repeat(limit), limit).is_ok());
    assert!(check_characters(&"\u{1f600}".repeat(limit), limit).is_ok());
    assert_eq!(
        check_characters(&"x".repeat(limit + 1), limit),
        Err(LimitError::Characters {
            actual: limit + 1,
            limit
        })
    );
    // Every DM text of the most characters fits the DM's byte bound.
    assert!("\u{1f600}".repeat(limit).len() <= hub_core::direct_message::DIRECT_MESSAGE_TEXT_BYTES);
}

#[test]
fn bounded_string_counts_utf8_bytes_at_boundaries() {
    let euro = '\u{20ac}';
    let minus_one = BoundedString::<4>::new("abc".to_owned()).unwrap();
    assert_eq!(minus_one.len(), 3);
    assert!(!minus_one.is_empty());
    assert_eq!(minus_one.as_str(), "abc");

    let exact_value = format!("a{euro}");
    let exact = BoundedString::<4>::try_from(exact_value.clone()).unwrap();
    assert_eq!(exact.as_ref(), exact_value);
    assert_eq!(exact.into_inner(), exact_value);

    let over_limit = format!("ab{euro}");
    assert_eq!(
        BoundedString::<4>::new(over_limit),
        Err(LimitError::StringBytes {
            actual: 5,
            limit: 4
        })
    );
}

#[test]
fn bounded_vec_enforces_minus_one_exact_and_plus_one() {
    let minus_one = BoundedVec::<u16, 2>::new(vec![1]).unwrap();
    assert_eq!(minus_one.len(), 1);
    assert!(!minus_one.is_empty());
    assert_eq!(minus_one.as_slice(), &[1]);

    let exact = BoundedVec::<u16, 2>::try_from(vec![1, 2]).unwrap();
    assert_eq!(exact.as_ref(), &[1, 2]);
    assert_eq!(exact.into_inner(), vec![1, 2]);

    assert_eq!(
        BoundedVec::<u16, 2>::new(vec![1, 2, 3]),
        Err(LimitError::Items {
            actual: 3,
            limit: 2
        })
    );
}

#[test]
fn bounded_types_roundtrip_through_postcard() {
    let bytes = BoundedBytes::<8>::new(vec![1, 2, 3]).unwrap();
    let encoded = postcard::to_allocvec(&bytes).unwrap();
    assert_eq!(
        postcard::from_bytes::<BoundedBytes<8>>(&encoded).unwrap(),
        bytes
    );

    let string = BoundedString::<8>::new("hub".to_owned()).unwrap();
    let encoded = postcard::to_allocvec(&string).unwrap();
    assert_eq!(
        postcard::from_bytes::<BoundedString<8>>(&encoded).unwrap(),
        string
    );

    let items = BoundedVec::<u16, 8>::new(vec![1, 128, 512]).unwrap();
    let encoded = postcard::to_allocvec(&items).unwrap();
    assert_eq!(
        postcard::from_bytes::<BoundedVec<u16, 8>>(&encoded).unwrap(),
        items
    );
}

#[test]
fn declared_oversize_is_rejected_by_bounded_deserializers() {
    let bytes_error = postcard::from_bytes::<BoundedBytes<2>>(&[3, 1, 2, 3]).unwrap_err();
    assert_eq!(bytes_error, postcard::Error::SerdeDeCustom);

    let string_error =
        postcard::from_bytes::<BoundedString<2>>(&[3, b'h', b'u', b'b']).unwrap_err();
    assert_eq!(string_error, postcard::Error::SerdeDeCustom);

    let sequence_error = postcard::from_bytes::<BoundedVec<u8, 2>>(&[3, 1, 2, 3]).unwrap_err();
    assert_eq!(sequence_error, postcard::Error::SerdeDeCustom);
}

#[test]
fn sequence_without_size_hint_is_counted() {
    static DESERIALIZED_ITEMS: AtomicUsize = AtomicUsize::new(0);

    #[derive(Debug)]
    struct Counted;

    impl<'de> Deserialize<'de> for Counted {
        fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
        where
            D: Deserializer<'de>,
        {
            DESERIALIZED_ITEMS.fetch_add(1, Ordering::SeqCst);
            u8::deserialize(deserializer)?;
            Ok(Self)
        }
    }

    struct NoHint {
        remaining: usize,
    }

    impl Iterator for NoHint {
        type Item = u8;

        fn next(&mut self) -> Option<Self::Item> {
            if self.remaining == 0 {
                return None;
            }
            self.remaining -= 1;
            Some(1)
        }

        fn size_hint(&self) -> (usize, Option<usize>) {
            (0, None)
        }
    }

    let deserializer =
        serde::de::value::SeqDeserializer::<_, serde::de::value::Error>::new(NoHint {
            remaining: 3,
        });
    DESERIALIZED_ITEMS.store(0, Ordering::SeqCst);
    let error = BoundedVec::<Counted, 2>::deserialize(deserializer).unwrap_err();
    assert!(error.to_string().contains("item count exceeds limit"));
    assert_eq!(DESERIALIZED_ITEMS.load(Ordering::SeqCst), 2);
}

#[test]
fn bounded_string_rejects_invalid_utf8() {
    let error = postcard::from_bytes::<BoundedString<8>>(&[1, 0xff]).unwrap_err();
    assert_eq!(error, postcard::Error::DeserializeBadUtf8);
}

#[test]
fn zero_limits_accept_only_empty_values() {
    assert!(BoundedBytes::<0>::new(Vec::new()).unwrap().is_empty());
    assert!(BoundedString::<0>::new(String::new()).unwrap().is_empty());
    assert!(BoundedVec::<u8, 0>::new(Vec::new()).unwrap().is_empty());

    assert!(BoundedBytes::<0>::new(vec![1]).is_err());
    assert!(BoundedString::<0>::new("x".to_owned()).is_err());
    assert!(BoundedVec::<u8, 0>::new(vec![1]).is_err());
}
