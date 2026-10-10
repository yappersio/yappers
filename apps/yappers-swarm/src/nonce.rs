//! The markers every sent item carries in its text, so any device's view can
//! be matched back to the ledger: `[n:<12 hex>]` names the item, and an edit
//! adds `[e:<12 hex>]`, which makes the edit's own arrival observable too.

use crate::prng::fnv1a;

const HEX_LEN: usize = 12;

/// The item nonce of `key` in the run seeded `seed`.
#[must_use]
pub fn item_nonce(seed: u64, key: &str) -> String {
    derive(seed, key, "item")
}

/// The nonce an edit of `key` adds.
#[must_use]
pub fn edit_nonce(seed: u64, key: &str) -> String {
    derive(seed, key, "edit")
}

fn derive(seed: u64, key: &str, salt: &str) -> String {
    let mut bytes = Vec::with_capacity(key.len() + salt.len() + 9);
    bytes.extend_from_slice(&seed.to_le_bytes());
    bytes.extend_from_slice(salt.as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(key.as_bytes());
    let first = fnv1a(&bytes);
    bytes.push(1);
    let second = fnv1a(&bytes);
    let mut out = crate::hex(&first.to_be_bytes());
    out.push_str(&crate::hex(&second.to_be_bytes()));
    out.truncate(HEX_LEN);
    out
}

#[must_use]
pub fn item_marker(nonce: &str) -> String {
    format!("[n:{nonce}]")
}

#[must_use]
pub fn edit_marker(nonce: &str) -> String {
    format!("[e:{nonce}]")
}

/// A marker found in a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Marker {
    Item(String),
    Edit(String),
}

impl Marker {
    #[must_use]
    pub fn nonce(&self) -> &str {
        match self {
            Self::Item(nonce) | Self::Edit(nonce) => nonce,
        }
    }
}

/// Every marker in `text`, in order.
#[must_use]
pub fn markers(text: &str) -> Vec<Marker> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut index = 0;
    while index + 4 + HEX_LEN < bytes.len() + 1 {
        if bytes[index] == b'['
            && matches!(bytes.get(index + 1), Some(b'n' | b'e'))
            && bytes.get(index + 2) == Some(&b':')
            && bytes.get(index + 3 + HEX_LEN) == Some(&b']')
        {
            let body = &bytes[index + 3..index + 3 + HEX_LEN];
            if body.iter().all(|byte| byte.is_ascii_hexdigit()) {
                let nonce = String::from_utf8_lossy(body).into_owned();
                found.push(if bytes[index + 1] == b'n' {
                    Marker::Item(nonce)
                } else {
                    Marker::Edit(nonce)
                });
                index += 4 + HEX_LEN;
                continue;
            }
        }
        index += 1;
    }
    found
}

/// The item nonce `text` carries, if any.
#[must_use]
pub fn item_of(text: &str) -> Option<String> {
    markers(text).into_iter().find_map(|marker| match marker {
        Marker::Item(nonce) => Some(nonce),
        Marker::Edit(_) => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_round_trip() {
        let item = item_nonce(42, "dm0001");
        let edit = edit_nonce(42, "dm0001");
        assert_eq!(item.len(), HEX_LEN);
        assert_ne!(item, edit);
        assert_eq!(item, item_nonce(42, "dm0001"));
        let text = format!(
            "hello {} edited {} bye",
            item_marker(&item),
            edit_marker(&edit)
        );
        assert_eq!(
            markers(&text),
            vec![Marker::Item(item.clone()), Marker::Edit(edit)]
        );
        assert_eq!(item_of(&text), Some(item));
        assert!(markers("[n:xyz] [n:12345678901]").is_empty());
    }
}
