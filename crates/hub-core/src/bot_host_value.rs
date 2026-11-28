//! The typed values a Yapp host call carries (docs/design/bot-accounts.md, "Yapp host calls"):
//! a call's params and a reply's result. A small canonical, JSON-like encoding with its own
//! decoder, so every bound holds before anything is built from the bytes:
//!
//! - the byte length is checked first (the caller's bound: 8 KiB for params, 64 KiB for a
//!   result);
//! - nesting stops at depth 8, so hostile input cannot exhaust the stack;
//! - at most 64 map keys in all, each unique, in strictly ascending byte order (canonical), and
//!   none of `__proto__`, `constructor` or `prototype`;
//! - numbers are 64-bit integers or finite floats (no NaN, no infinity); strings are UTF-8.
//!
//! Encoding, one tag byte then: `0` null, `1` false, `2` true, `3` integer (zigzag varint),
//! `4` float (8 bytes, little-endian IEEE 754, finite),
//! `5` string (varint length, UTF-8), `6` list (varint count, items), `7` map (varint count,
//! then key string and value pairs, keys strictly ascending).
//!
//! JSON text (a Yapp host call's params, a bot's result) is read by a strict parser: a key
//! written twice is refused rather than silently keeping the last one, and the value's own
//! bounds are checked as its canonical bytes are.

use serde_json::Value;

/// The deepest a value nests: a list or map at the top is depth 1.
pub const HOST_VALUE_DEPTH: usize = 8;
/// The most map keys one value holds, all maps together.
pub const HOST_VALUE_KEYS: usize = 64;
/// The keys a JavaScript reader could turn into prototype pollution.
const FORBIDDEN_KEYS: [&str; 3] = ["__proto__", "constructor", "prototype"];

/// One value.
#[derive(Clone, Debug, PartialEq)]
pub enum HostValue {
    Null,
    Bool(bool),
    Integer(i64),
    Float(f64),
    String(String),
    List(Vec<HostValue>),
    /// Keys strictly ascending, as the encoding holds them.
    Map(Vec<(String, HostValue)>),
}

/// Why bytes are no host value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HostValueError {
    #[error("the value is larger than its bound")]
    TooLarge,
    #[error("the value nests deeper than 8")]
    TooDeep,
    #[error("the value holds more than 64 keys")]
    TooManyKeys,
    #[error("a map's keys are not unique and ascending")]
    KeyOrder,
    #[error("a key is forbidden")]
    ForbiddenKey,
    #[error("a number is not finite")]
    NotFinite,
    #[error("the bytes are no canonical value")]
    Malformed,
}

/// The most items a list or map reserves before its items are read: a hostile count within the
/// byte bound still reserves little at every level of nesting; the vector grows as items arrive.
pub const HOST_VALUE_INITIAL_CAPACITY: usize = 256;

/// What a list or map of `count` items reserves up front.
#[must_use]
pub const fn initial_capacity(count: usize) -> usize {
    if count < HOST_VALUE_INITIAL_CAPACITY {
        count
    } else {
        HOST_VALUE_INITIAL_CAPACITY
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    keys: usize,
}

impl Reader<'_> {
    fn byte(&mut self) -> Result<u8, HostValueError> {
        let byte = *self.bytes.get(self.at).ok_or(HostValueError::Malformed)?;
        self.at += 1;
        Ok(byte)
    }

    fn varint(&mut self) -> Result<u64, HostValueError> {
        let mut value = 0_u64;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            // The tenth byte holds only the top bit of a 64-bit value.
            if shift == 63 && byte > 1 {
                return Err(HostValueError::Malformed);
            }
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                // A canonical varint has no trailing zero group.
                if byte == 0 && shift > 0 {
                    return Err(HostValueError::Malformed);
                }
                return Ok(value);
            }
        }
        Err(HostValueError::Malformed)
    }

    fn length(&mut self) -> Result<usize, HostValueError> {
        let length = usize::try_from(self.varint()?).map_err(|_| HostValueError::Malformed)?;
        // No count can be larger than the bytes left: a hostile count allocates nothing.
        if length > self.bytes.len() - self.at {
            return Err(HostValueError::Malformed);
        }
        Ok(length)
    }

    fn string(&mut self) -> Result<String, HostValueError> {
        let length = self.length()?;
        let bytes = &self.bytes[self.at..self.at + length];
        self.at += length;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| HostValueError::Malformed)
    }

    fn value(&mut self, depth: usize) -> Result<HostValue, HostValueError> {
        Ok(match self.byte()? {
            0 => HostValue::Null,
            1 => HostValue::Bool(false),
            2 => HostValue::Bool(true),
            3 => {
                let zigzag = self.varint()?;
                HostValue::Integer(((zigzag >> 1) as i64) ^ -((zigzag & 1) as i64))
            }
            4 => {
                let end = self.at + 8;
                let bytes: [u8; 8] = self
                    .bytes
                    .get(self.at..end)
                    .ok_or(HostValueError::Malformed)?
                    .try_into()
                    .map_err(|_| HostValueError::Malformed)?;
                self.at = end;
                let value = f64::from_le_bytes(bytes);
                if !value.is_finite() {
                    return Err(HostValueError::NotFinite);
                }
                HostValue::Float(value)
            }
            5 => HostValue::String(self.string()?),
            6 | 7 => {
                if depth >= HOST_VALUE_DEPTH {
                    return Err(HostValueError::TooDeep);
                }
                let map = self.bytes[self.at - 1] == 7;
                let count = self.length()?;
                if map {
                    let mut entries = Vec::with_capacity(initial_capacity(count));
                    for _ in 0..count {
                        self.keys += 1;
                        if self.keys > HOST_VALUE_KEYS {
                            return Err(HostValueError::TooManyKeys);
                        }
                        let key = self.string()?;
                        if FORBIDDEN_KEYS.contains(&key.as_str()) {
                            return Err(HostValueError::ForbiddenKey);
                        }
                        if entries
                            .last()
                            .is_some_and(|(previous, _): &(String, HostValue)| {
                                previous.as_bytes() >= key.as_bytes()
                            })
                        {
                            return Err(HostValueError::KeyOrder);
                        }
                        let value = self.value(depth + 1)?;
                        entries.push((key, value));
                    }
                    HostValue::Map(entries)
                } else {
                    let mut items = Vec::with_capacity(initial_capacity(count));
                    for _ in 0..count {
                        items.push(self.value(depth + 1)?);
                    }
                    HostValue::List(items)
                }
            }
            _ => return Err(HostValueError::Malformed),
        })
    }
}

impl HostValue {
    /// Decodes `bytes`, at most `bound` of them, as one canonical value.
    pub fn decode(bytes: &[u8], bound: usize) -> Result<Self, HostValueError> {
        if bytes.len() > bound {
            return Err(HostValueError::TooLarge);
        }
        let mut reader = Reader {
            bytes,
            at: 0,
            keys: 0,
        };
        let value = reader.value(0)?;
        if reader.at != bytes.len() {
            return Err(HostValueError::Malformed);
        }
        Ok(value)
    }

    /// Reads one JSON value, strict about duplicate keys: `{"a":1,"a":2}` is refused, never
    /// silently read as the last one. The value's depth, key count, forbidden keys and number
    /// finiteness are checked as [`Self::encode`] checks them.
    pub fn from_json_str(text: &str) -> Result<Self, HostValueError> {
        let value: StrictJson =
            serde_json::from_str(text).map_err(|_| HostValueError::Malformed)?;
        Self::checked(value.0)
    }

    /// Reads an already parsed JSON value. A duplicate key is already gone from a
    /// [`Value`], so only text read through [`Self::from_json_str`] refuses one.
    pub fn from_json_value(value: &Value) -> Result<Self, HostValueError> {
        fn convert(value: &Value) -> HostValue {
            match value {
                Value::Null => HostValue::Null,
                Value::Bool(value) => HostValue::Bool(*value),
                Value::Number(number) => match number.as_i64() {
                    Some(integer) => HostValue::Integer(integer),
                    None => HostValue::Float(number.as_f64().unwrap_or_default()),
                },
                Value::String(text) => HostValue::String(text.clone()),
                Value::Array(items) => HostValue::List(items.iter().map(convert).collect()),
                Value::Object(map) => HostValue::Map(
                    map.iter()
                        .map(|(key, value)| (key.clone(), convert(value)))
                        .collect(),
                ),
            }
        }
        Self::checked(convert(value))
    }

    /// This value as JSON. Every float is finite and every map is ordered by bytes already.
    pub fn to_json_value(&self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Bool(value) => Value::Bool(*value),
            Self::Integer(integer) => Value::from(*integer),
            Self::Float(float) => {
                serde_json::Number::from_f64(*float).map_or(Value::Null, Value::Number)
            }
            Self::String(text) => Value::String(text.clone()),
            Self::List(items) => Value::Array(items.iter().map(Self::to_json_value).collect()),
            Self::Map(entries) => Value::Object(
                entries
                    .iter()
                    .map(|(key, value)| (key.clone(), value.to_json_value()))
                    .collect(),
            ),
        }
    }

    /// The same checks the canonical encoding applies to a value built in memory.
    fn checked(value: HostValue) -> Result<Self, HostValueError> {
        value.encode(usize::MAX)?;
        Ok(value)
    }

    /// The canonical bytes of this value, checked as [`Self::decode`] checks them.
    pub fn encode(&self, bound: usize) -> Result<Vec<u8>, HostValueError> {
        let mut out = Vec::new();
        self.write(&mut out);
        // The writer sorts nothing: decoding its output checks keys, depth and finiteness.
        Self::decode(&out, bound)?;
        Ok(out)
    }

    fn write(&self, out: &mut Vec<u8>) {
        fn varint(out: &mut Vec<u8>, mut value: u64) {
            loop {
                let byte = (value & 0x7f) as u8;
                value >>= 7;
                if value == 0 {
                    out.push(byte);
                    return;
                }
                out.push(byte | 0x80);
            }
        }
        fn string(out: &mut Vec<u8>, text: &str) {
            varint(out, text.len() as u64);
            out.extend_from_slice(text.as_bytes());
        }
        match self {
            Self::Null => out.push(0),
            Self::Bool(false) => out.push(1),
            Self::Bool(true) => out.push(2),
            Self::Integer(value) => {
                out.push(3);
                varint(out, ((value << 1) ^ (value >> 63)) as u64);
            }
            Self::Float(value) => {
                out.push(4);
                out.extend_from_slice(&value.to_le_bytes());
            }
            Self::String(text) => {
                out.push(5);
                string(out, text);
            }
            Self::List(items) => {
                out.push(6);
                varint(out, items.len() as u64);
                for item in items {
                    item.write(out);
                }
            }
            Self::Map(entries) => {
                out.push(7);
                varint(out, entries.len() as u64);
                for (key, value) in entries {
                    string(out, key);
                    value.write(out);
                }
            }
        }
    }
}

/// A JSON value read strictly: a key written twice is an error, not a silent overwrite.
struct StrictJson(HostValue);

impl<'de> serde::Deserialize<'de> for StrictJson {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer
            .deserialize_any(StrictJsonVisitor)
            .map(StrictJson)
    }
}

struct StrictJsonVisitor;

impl<'de> serde::de::Visitor<'de> for StrictJsonVisitor {
    type Value = HostValue;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_unit<E>(self) -> Result<HostValue, E> {
        Ok(HostValue::Null)
    }

    fn visit_none<E>(self) -> Result<HostValue, E> {
        Ok(HostValue::Null)
    }

    fn visit_some<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<HostValue, D::Error> {
        deserializer.deserialize_any(self)
    }

    fn visit_bool<E>(self, value: bool) -> Result<HostValue, E> {
        Ok(HostValue::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<HostValue, E> {
        Ok(HostValue::Integer(value))
    }

    fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<HostValue, E> {
        Ok(i64::try_from(value).map_or(HostValue::Float(value as f64), HostValue::Integer))
    }

    fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<HostValue, E> {
        if value.is_finite() {
            Ok(HostValue::Float(value))
        } else {
            Err(E::custom("a number is not finite"))
        }
    }

    fn visit_str<E>(self, value: &str) -> Result<HostValue, E> {
        Ok(HostValue::String(value.to_owned()))
    }

    fn visit_string<E>(self, value: String) -> Result<HostValue, E> {
        Ok(HostValue::String(value))
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<HostValue, A::Error> {
        let mut items = Vec::new();
        while let Some(StrictJson(item)) = seq.next_element()? {
            items.push(item);
        }
        Ok(HostValue::List(items))
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<HostValue, A::Error> {
        let mut entries = std::collections::BTreeMap::new();
        while let Some(key) = map.next_key::<String>()? {
            let StrictJson(value) = map.next_value()?;
            if entries.insert(key, value).is_some() {
                return Err(serde::de::Error::custom("a key is written twice"));
            }
        }
        Ok(HostValue::Map(entries.into_iter().collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_reads_into_canonical_values_and_back() {
        let value =
            HostValue::from_json_str(r#"{"b": [1, 2.5, "x", null, true], "a": -3}"#).unwrap();
        assert_eq!(
            value,
            HostValue::Map(vec![
                ("a".to_owned(), HostValue::Integer(-3)),
                (
                    "b".to_owned(),
                    HostValue::List(vec![
                        HostValue::Integer(1),
                        HostValue::Float(2.5),
                        HostValue::String("x".to_owned()),
                        HostValue::Null,
                        HostValue::Bool(true),
                    ])
                ),
            ])
        );
        assert_eq!(
            value.to_json_value(),
            serde_json::json!({"a": -3, "b": [1, 2.5, "x", null, true]})
        );
        let json = serde_json::json!({"n": [0.5, [-1, {"k": false}]]});
        assert_eq!(
            HostValue::from_json_value(&json).unwrap().to_json_value(),
            json
        );
    }

    #[test]
    fn strict_json_refuses_duplicates_forbidden_keys_and_bounds() {
        for hostile in [
            r#"{"a": 1, "a": 2}"#,
            r#"{"b": {"x": 1, "x": 1}}"#,
            r#"{"__proto__": 1}"#,
            r#"{"constructor": {}}"#,
            r#"{"prototype": {}}"#,
            "[[[[[[[[[1]]]]]]]]]",
            "not json",
        ] {
            assert!(HostValue::from_json_str(hostile).is_err(), "{hostile}");
        }
        let many = format!(
            "{{{}}}",
            (0..65)
                .map(|index| format!("\"k{index:02}\": 0"))
                .collect::<Vec<_>>()
                .join(",")
        );
        assert!(HostValue::from_json_str(&many).is_err());
        assert!(HostValue::from_json_str("\"x\"").is_ok());
    }
}
