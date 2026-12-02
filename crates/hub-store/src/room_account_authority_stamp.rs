//! Change stamps for an account's room authority inputs (ADR 0055 plan slice
//! P3): one small read that tells a caller caching an accepted room account
//! authority whether anything it was built from may have changed.
//!
//! The local account's authority is built from its governance closure alone,
//! which the account's `GOVERNANCE_FRONTIER` row names: every governance
//! append or closure merge rewrites that row, and a governance operation
//! always joins the frontier it is appended to, so the row never returns to
//! an earlier value. A peer's authority is built from the peer-governance
//! closure this device holds for it, named by the pair's
//! `PEER_GOVERNANCE_FRONTIER` row -- its evidence set hash and revision --
//! and from the peer's trusted manifests, whose per-account `MANIFEST_STATE`
//! row every trusted insert rewrites with a fresh, ever-growing revision. A
//! stamp is those rows' raw bytes, read in one transaction: equal stamps
//! mean equal inputs.
//!
//! A stamp never grants authority and validates nothing; it only says when
//! a cached authority must be rebuilt, the same optimistic change detection
//! `PeerGovernanceRepository::persisted_frontier_token` offers.

use hub_core::ids::AccountId;
use redb::{ReadableDatabase, TableDefinition};

use crate::{Store, StoreError, peer_governance, schema};

/// What one account's room authority was built from, as of one read (see
/// the module doc). Compare two stamps of the same account for equality;
/// nothing else about one is meaningful.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomAccountAuthorityStamp {
    governance_frontier: Option<Vec<u8>>,
    trusted_manifests: Option<Vec<u8>>,
}

impl RoomAccountAuthorityStamp {
    /// Whether this store holds any governance for the account: false only
    /// before its first governance operation, or, for a peer, before this
    /// device stored any of the peer's governance.
    #[must_use]
    pub const fn has_governance(&self) -> bool {
        self.governance_frontier.is_some()
    }
}

impl Store {
    /// The stamp of the local account `account_id`'s room authority: its
    /// governance frontier row.
    pub fn local_account_authority_stamp(
        &self,
        account_id: AccountId,
    ) -> Result<RoomAccountAuthorityStamp, StoreError> {
        let read = self.database().begin_read()?;
        Ok(RoomAccountAuthorityStamp {
            governance_frontier: raw_value(
                &read,
                schema::GOVERNANCE_FRONTIER,
                account_id.as_bytes(),
            )?,
            trusted_manifests: None,
        })
    }

    /// The stamp of the peer `peer_account_id`'s room authority as
    /// `local_account_id` holds it: the pair's peer-governance frontier row
    /// and the peer's trusted-manifest usage row, from one snapshot.
    pub fn peer_account_authority_stamp(
        &self,
        local_account_id: AccountId,
        peer_account_id: AccountId,
    ) -> Result<RoomAccountAuthorityStamp, StoreError> {
        let read = self.database().begin_read()?;
        let frontier_key = peer_governance::frontier_key(local_account_id, peer_account_id);
        Ok(RoomAccountAuthorityStamp {
            governance_frontier: raw_value(
                &read,
                schema::PEER_GOVERNANCE_FRONTIER,
                frontier_key.as_slice(),
            )?,
            trusted_manifests: raw_value(
                &read,
                schema::MANIFEST_STATE,
                peer_account_id.as_bytes(),
            )?,
        })
    }
}

impl Store {
    /// [`Self::peer_account_authority_stamp`] of each of `peer_account_ids`,
    /// in order, from one snapshot: what an off-lock rotation compares, under
    /// its room's lock, with what it read before it sealed.
    pub fn peer_account_authority_stamps(
        &self,
        local_account_id: AccountId,
        peer_account_ids: &[AccountId],
    ) -> Result<Vec<RoomAccountAuthorityStamp>, StoreError> {
        let read = self.database().begin_read()?;
        let frontiers = read.open_table(schema::PEER_GOVERNANCE_FRONTIER)?;
        let manifests = read.open_table(schema::MANIFEST_STATE)?;
        let mut stamps = Vec::with_capacity(peer_account_ids.len());
        for peer_account_id in peer_account_ids {
            let frontier_key = peer_governance::frontier_key(local_account_id, *peer_account_id);
            stamps.push(RoomAccountAuthorityStamp {
                governance_frontier: frontiers
                    .get(frontier_key.as_slice())?
                    .map(|value| value.value().to_vec()),
                trusted_manifests: manifests
                    .get(peer_account_id.as_bytes().as_slice())?
                    .map(|value| value.value().to_vec()),
            });
        }
        Ok(stamps)
    }
}

fn raw_value(
    read: &redb::ReadTransaction,
    table: TableDefinition<&[u8], &[u8]>,
    key: &[u8],
) -> Result<Option<Vec<u8>>, StoreError> {
    let table = read.open_table(table)?;
    let value = table.get(key)?.map(|value| value.value().to_vec());
    Ok(value)
}
