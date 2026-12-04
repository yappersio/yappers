//! Bounded current card cache framing. Unknown canonical fields remain typed and read-only.
#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;

struct Cursor<'a>(&'a [u8]);
impl<'a> Cursor<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], HubCardStoreError> {
        let (value, rest) = self
            .0
            .split_at_checked(count)
            .ok_or(HubCardStoreError::Corrupt("HubCard value is truncated"))?;
        self.0 = rest;
        Ok(value)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], HubCardStoreError> {
        self.take(N)?
            .try_into()
            .map_err(|_| HubCardStoreError::Corrupt("HubCard field length is invalid"))
    }
    fn u32(&mut self) -> Result<usize, HubCardStoreError> {
        usize::try_from(u32::from_be_bytes(self.array()?))
            .map_err(|_| HubCardStoreError::Corrupt("HubCard length exceeds platform bound"))
    }
    fn card(&mut self) -> Result<HubCard, HubCardStoreError> {
        if u16::from_be_bytes(self.array()?) != VALUE_VERSION {
            return Err(HubCardStoreError::Corrupt(
                "HubCard value version is unsupported",
            ));
        }
        let length = self.u32()?;
        if length > HUB_CARD_NETWORK_BODY_BYTES {
            return Err(HubCardStoreError::Corrupt(
                "HubCard value length is invalid",
            ));
        }
        decode_canonical_body(self.take(length)?).map_err(canonical_error)
    }
}

fn canonical_error(error: CanonicalWireError) -> HubCardStoreError {
    match error {
        CanonicalWireError::Unknown(_) => HubCardStoreError::Canonical(error),
        _ => HubCardStoreError::Corrupt("HubCard canonical value is invalid"),
    }
}

/// Decodes one bounded card and optional detached authority without interpreting future fields.
pub(super) fn decode_stored_value(
    encoded: &[u8],
) -> Result<(HubCard, Option<CardAuthority>), HubCardStoreError> {
    let mut input = Cursor(encoded);
    let card = input.card()?;
    if input.0.is_empty() {
        return Ok((card, None));
    }
    if input.array::<1>()? != [DETACHED_AUTHORITY_TAG] {
        return Err(HubCardStoreError::Corrupt(
            "HubCard detached authority header is invalid",
        ));
    }
    let local_account = AccountId::from_bytes(input.array()?);
    let manifest_len = input.u32()?;
    let reachable_len = input.u32()?;
    let base_count = input
        .u32()?
        .checked_sub(1)
        .map(|count| {
            u32::try_from(count)
                .map_err(|_| HubCardStoreError::Corrupt("HubCard base count is invalid"))
        })
        .transpose()?;
    if manifest_len > DEVICE_MANIFEST_BODY_BYTES || reachable_len > MAX_PEER_GOVERNANCE_RECORDS {
        return Err(HubCardStoreError::Corrupt(
            "HubCard detached authority bounds are invalid",
        ));
    }
    let manifest: DeviceManifest =
        decode_canonical_body(input.take(manifest_len)?).map_err(canonical_error)?;
    if local_account == manifest.id_body.account_id {
        return Err(HubCardStoreError::Corrupt(
            "HubCard detached authority scope is invalid",
        ));
    }
    let reachable = sorted_ids(&mut input, reachable_len)?;
    let base = match base_count {
        None => None,
        Some(count) => {
            let heads_len = input.u32()?;
            if heads_len > hub_core::limits::GOVERNANCE_HEADS_PARENTS {
                return Err(HubCardStoreError::Corrupt(
                    "HubCard detached base bounds are invalid",
                ));
            }
            let covered_heads = sorted_ids(&mut input, heads_len)?.into_iter().collect();
            let devices_len = input.u32()?;
            if devices_len > MAX_PEER_GOVERNANCE_RECORDS {
                return Err(HubCardStoreError::Corrupt(
                    "HubCard detached base bounds are invalid",
                ));
            }
            let mut devices = BTreeSet::new();
            for _ in 0..devices_len {
                let digest = input.array::<32>()?;
                if devices.last().is_some_and(|last| *last >= digest) {
                    return Err(HubCardStoreError::Corrupt(
                        "HubCard detached base digests are not sorted and unique",
                    ));
                }
                devices.insert(digest);
            }
            Some(CardBase {
                count,
                covered_heads,
                devices,
            })
        }
    };
    if !input.0.is_empty() {
        return Err(HubCardStoreError::Corrupt(
            "HubCard detached authority length is invalid",
        ));
    }
    Ok((
        card,
        Some(CardAuthority {
            local_account: Some(local_account),
            manifest,
            reachable,
            base,
        }),
    ))
}

/// `count` governance ids, strictly ascending.
fn sorted_ids(
    input: &mut Cursor<'_>,
    count: usize,
) -> Result<BTreeSet<GovernanceOpId>, HubCardStoreError> {
    let mut ids = BTreeSet::new();
    for _ in 0..count {
        let operation_id = GovernanceOpId::from_bytes(input.array()?);
        if ids.last().is_some_and(|last| *last >= operation_id) {
            return Err(HubCardStoreError::Corrupt(
                "HubCard detached governance ids are not sorted and unique",
            ));
        }
        ids.insert(operation_id);
    }
    Ok(ids)
}

/// Decodes a local card value, rejecting trailing authority or malformed framing.
pub(crate) fn decode_value(encoded: &[u8]) -> Result<HubCard, HubCardStoreError> {
    let mut input = Cursor(encoded);
    let card = input.card()?;
    if !input.0.is_empty() {
        return Err(HubCardStoreError::Corrupt(
            "HubCard value length is invalid",
        ));
    }
    Ok(card)
}

/// Separates unsupported account scopes for health inspection without granting their rights.
pub(super) fn supported_accounts<T>(
    table: &T,
) -> Result<(Vec<AccountId>, BTreeSet<AccountId>), HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut supported = Vec::new();
    let mut unknown = BTreeSet::new();
    for account in card_accounts(table)? {
        match account_cards(table, account) {
            Ok(_) => supported.push(account),
            Err(HubCardStoreError::Canonical(CanonicalWireError::Unknown(_))) => {
                unknown.insert(account);
            }
            Err(error) => return Err(error),
        }
    }
    Ok((supported, unknown))
}

#[cfg(test)]
#[path = "stored_tests.rs"]
mod tests;
