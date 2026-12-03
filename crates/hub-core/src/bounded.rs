use std::{fmt, marker::PhantomData};

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, DeserializeSeed, SeqAccess, Visitor},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LimitError {
    #[error("byte length exceeds limit: {actual} > {limit}")]
    Bytes { actual: usize, limit: usize },
    #[error("string byte length exceeds limit: {actual} > {limit}")]
    StringBytes { actual: usize, limit: usize },
    #[error("item count exceeds limit: {actual} > {limit}")]
    Items { actual: usize, limit: usize },
    #[error("character count exceeds limit: {actual} > {limit}")]
    Characters { actual: usize, limit: usize },
}

/// Refuses `text` past `limit` characters (Unicode scalar values, what
/// `str::chars` counts): a bound a person reads, beside any byte bound.
pub fn check_characters(text: &str, limit: usize) -> Result<(), LimitError> {
    let actual = text.chars().count();
    if actual > limit {
        return Err(LimitError::Characters { actual, limit });
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundedBytes<const N: usize>(Vec<u8>);

impl<const N: usize> BoundedBytes<N> {
    pub fn new(bytes: Vec<u8>) -> Result<Self, LimitError> {
        check_bytes::<N>(bytes.len())?;
        Ok(Self(bytes))
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    #[must_use]
    pub fn into_inner(self) -> Vec<u8> {
        self.0
    }
}

impl<const N: usize> TryFrom<Vec<u8>> for BoundedBytes<N> {
    type Error = LimitError;

    fn try_from(value: Vec<u8>) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl<const N: usize> AsRef<[u8]> for BoundedBytes<N> {
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl<const N: usize> Serialize for BoundedBytes<N> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_bytes(&self.0)
    }
}

impl<'de, const N: usize> Deserialize<'de> for BoundedBytes<N> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_bytes(BytesVisitor::<N>)
    }
}

struct BytesVisitor<const N: usize>;

impl<'de, const N: usize> Visitor<'de> for BytesVisitor<N> {
    type Value = BoundedBytes<N>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "at most {N} bytes")
    }

    fn visit_bytes<E>(self, value: &[u8]) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        check_bytes::<N>(value.len()).map_err(E::custom)?;
        Ok(BoundedBytes(value.to_vec()))
    }

    fn visit_borrowed_bytes<E>(self, value: &'de [u8]) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        self.visit_bytes(value)
    }

    fn visit_byte_buf<E>(self, value: Vec<u8>) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        BoundedBytes::new(value).map_err(E::custom)
    }

    fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let declared = checked_size_hint::<A::Error>(sequence.size_hint(), N, LimitKind::Bytes)?;
        let mut bytes = Vec::with_capacity(cautious_capacity::<u8>(declared));

        while bytes.len() < N {
            match sequence.next_element()? {
                Some(byte) => bytes.push(byte),
                None => return Ok(BoundedBytes(bytes)),
            }
        }

        sequence.next_element_seed(RejectExtra::new(N, LimitKind::Bytes))?;

        Ok(BoundedBytes(bytes))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundedString<const N: usize>(String);

impl<const N: usize> BoundedString<N> {
    pub fn new(value: String) -> Result<Self, LimitError> {
        check_string::<N>(value.len())?;
        Ok(Self(value))
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn into_inner(self) -> String {
        self.0
    }
}

impl<const N: usize> TryFrom<String> for BoundedString<N> {
    type Error = LimitError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl<const N: usize> AsRef<str> for BoundedString<N> {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl<const N: usize> Serialize for BoundedString<N> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.0)
    }
}

impl<'de, const N: usize> Deserialize<'de> for BoundedString<N> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_str(StringVisitor::<N>)
    }
}

struct StringVisitor<const N: usize>;

impl<'de, const N: usize> Visitor<'de> for StringVisitor<N> {
    type Value = BoundedString<N>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "a UTF-8 string of at most {N} bytes")
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        check_string::<N>(value.len()).map_err(E::custom)?;
        Ok(BoundedString(value.to_owned()))
    }

    fn visit_borrowed_str<E>(self, value: &'de str) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        self.visit_str(value)
    }

    fn visit_string<E>(self, value: String) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        BoundedString::new(value).map_err(E::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundedVec<T, const N: usize>(Vec<T>);

impl<T, const N: usize> Default for BoundedVec<T, N> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T, const N: usize> BoundedVec<T, N> {
    pub fn new(items: Vec<T>) -> Result<Self, LimitError> {
        check_items::<N>(items.len())?;
        Ok(Self(items))
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[must_use]
    pub fn as_slice(&self) -> &[T] {
        &self.0
    }

    #[must_use]
    pub fn into_inner(self) -> Vec<T> {
        self.0
    }
}

impl<T, const N: usize> TryFrom<Vec<T>> for BoundedVec<T, N> {
    type Error = LimitError;

    fn try_from(value: Vec<T>) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl<T, const N: usize> AsRef<[T]> for BoundedVec<T, N> {
    fn as_ref(&self) -> &[T] {
        self.as_slice()
    }
}

impl<T, const N: usize> Serialize for BoundedVec<T, N>
where
    T: Serialize,
{
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.0.serialize(serializer)
    }
}

impl<'de, T, const N: usize> Deserialize<'de> for BoundedVec<T, N>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_seq(VecVisitor::<T, N>(PhantomData))
    }
}

struct VecVisitor<T, const N: usize>(PhantomData<fn() -> T>);

impl<'de, T, const N: usize> Visitor<'de> for VecVisitor<T, N>
where
    T: Deserialize<'de>,
{
    type Value = BoundedVec<T, N>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "a sequence of at most {N} items")
    }

    fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let declared = checked_size_hint::<A::Error>(sequence.size_hint(), N, LimitKind::Items)?;
        let mut items = Vec::with_capacity(cautious_capacity::<T>(declared));

        while items.len() < N {
            match sequence.next_element()? {
                Some(item) => items.push(item),
                None => return Ok(BoundedVec(items)),
            }
        }

        sequence.next_element_seed(RejectExtra::new(N, LimitKind::Items))?;

        Ok(BoundedVec(items))
    }
}

#[derive(Clone, Copy)]
enum LimitKind {
    Bytes,
    Items,
}

struct RejectExtra {
    limit: usize,
    kind: LimitKind,
}

impl RejectExtra {
    const fn new(limit: usize, kind: LimitKind) -> Self {
        Self { limit, kind }
    }
}

impl<'de> DeserializeSeed<'de> for RejectExtra {
    type Value = ();

    fn deserialize<D>(self, _deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: Deserializer<'de>,
    {
        let actual = self.limit.saturating_add(1);
        let error = match self.kind {
            LimitKind::Bytes => LimitError::Bytes {
                actual,
                limit: self.limit,
            },
            LimitKind::Items => LimitError::Items {
                actual,
                limit: self.limit,
            },
        };
        Err(<D::Error as de::Error>::custom(error))
    }
}

fn checked_size_hint<E>(
    size_hint: Option<usize>,
    limit: usize,
    kind: LimitKind,
) -> Result<Option<usize>, E>
where
    E: de::Error,
{
    if let Some(actual) = size_hint
        && actual > limit
    {
        let error = match kind {
            LimitKind::Bytes => LimitError::Bytes { actual, limit },
            LimitKind::Items => LimitError::Items { actual, limit },
        };
        return Err(E::custom(error));
    }

    Ok(size_hint)
}

/// The most memory a sequence's declared length reserves up front. A declared length is the
/// sender's word, bounded only by the bytes left in the message, which an element's minimum
/// encoding (one byte) undercuts by its in-memory size; past this, the vector grows as elements
/// actually decode (serde's own `size_hint::cautious` rule).
///
/// bound: object -- the size of one item; nothing accumulates.
const MAX_PREALLOCATED_BYTES: usize = 1024 * 1024;

fn cautious_capacity<T>(declared: Option<usize>) -> usize {
    declared
        .unwrap_or(0)
        .min(MAX_PREALLOCATED_BYTES / std::mem::size_of::<T>().max(1))
}

fn check_bytes<const N: usize>(actual: usize) -> Result<(), LimitError> {
    if actual > N {
        return Err(LimitError::Bytes { actual, limit: N });
    }
    Ok(())
}

fn check_string<const N: usize>(actual: usize) -> Result<(), LimitError> {
    if actual > N {
        return Err(LimitError::StringBytes { actual, limit: N });
    }
    Ok(())
}

fn check_items<const N: usize>(actual: usize) -> Result<(), LimitError> {
    if actual > N {
        return Err(LimitError::Items { actual, limit: N });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde::de::value::SeqDeserializer;

    use super::*;

    /// A sequence that declares `declared` elements and holds none, as a hostile message's
    /// length prefix does.
    struct Declares(usize);

    impl Iterator for Declares {
        type Item = u8;
        fn next(&mut self) -> Option<u8> {
            None
        }
        fn size_hint(&self) -> (usize, Option<usize>) {
            (self.0, Some(self.0))
        }
    }

    #[test]
    fn a_declared_length_reserves_no_more_than_the_cautious_bound() {
        type Wide = BoundedVec<[u64; 32], 1_048_576>;
        let deserializer: SeqDeserializer<_, de::value::Error> =
            SeqDeserializer::new(Declares(1_048_576));
        let wide = Wide::deserialize(deserializer).unwrap();
        assert!(wide.as_slice().is_empty());
        assert!(
            wide.into_inner().capacity() * 256 <= MAX_PREALLOCATED_BYTES,
            "a declared length reserved more than the cautious bound"
        );

        let deserializer: SeqDeserializer<_, de::value::Error> =
            SeqDeserializer::new(Declares(8_000_000));
        let bytes = BoundedBytes::<8_000_000>::deserialize(deserializer).unwrap();
        assert!(bytes.into_inner().capacity() <= MAX_PREALLOCATED_BYTES);
    }
}
