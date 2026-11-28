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
