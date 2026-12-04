//! Authenticated local live-card snapshots and atomic prepared writes; no mailbox routes.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod seed;
pub(crate) use seed::seed_recovery_route_floor_in_write;
pub(crate) use seed::seed_restored_route_in_write;
mod prepare;
pub(crate) use prepare::prepare_adopted_refresh_route_in_read;
pub(crate) use prepare::prepare_refresh_route_in_read;
pub(crate) use prepare::prepare_selected_refresh_route_in_read;
mod commit;
pub(crate) use commit::apply_checked_adopted_route_in_write;
pub(crate) use commit::apply_checked_refresh_route_in_write;
pub(crate) use commit::check_prepared_adopted_route_in_write;
pub(crate) use commit::check_prepared_refresh_route_in_write;
pub(crate) use commit::check_prepared_selected_route_in_write;
mod authority;
#[cfg(test)]
use authority::audited_authority_in_read;
use authority::authority_from_governance;
use authority::exact_authority_in_read;
use authority::historical_authority_in_read;
use authority::persisted_route_authority;
use authority::validate_prepared_transition;
mod guards;
use guards::apply_guard;
use guards::check_guard;
use guards::prepared_conflicted_local_route_removal_digest;
use guards::prepared_local_route_digest;
use guards::prepared_local_route_removal_digest;
use guards::raw_value;
use guards::validate_proposed_route_usage;
mod removal;
pub(crate) use removal::apply_checked_conflicted_removal_in_write;
pub(crate) use removal::apply_checked_removal_in_write;
pub(crate) use removal::check_prepared_conflicted_removal_in_write;
pub(crate) use removal::check_prepared_removal_in_write;
pub(crate) use removal::prepare_conflicted_removal_in_read;
pub(crate) use removal::prepare_removal_in_read;
mod read;
#[cfg(test)]
pub(crate) use read::audit;
use read::audit_routes;
pub(super) use read::current_in_read;
pub(super) use read::historical_current_in_read;

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::encode_canonical_body,
    governance::GovernanceEnvelope,
    hub_card::HubCard,
    ids::{AccountId, GovernanceOpId},
    limits::HUB_CARD_NETWORK_BODY_BYTES,
    manifest::DeviceManifest,
    wire::WireVersion,
};
use hub_viewbase::{ValidatedManifest, validate_complete_governance};
use redb::{ReadableTable, TableDefinition};

#[cfg(test)]
use crate::StoreError;
use crate::{governance, manifest, schema};
#[cfg(test)]
use redb::ReadableDatabase;

use super::{
    CURRENT_DESCRIPTOR_REVISION_KEY, HubCardPutOutcome, HubCardStoreError,
    MAX_CURRENT_DESCRIPTOR_BYTES, bounded_descriptor_value, decode_current_revision, decode_value,
    encode_current_revision, encode_value,
};

/// bound: live -- bounded by live state; rows of finished or removed items are deleted.
const MAX_LOCAL_ROUTES_TOTAL: usize = 64;
/// bound: live -- bounded by live state; rows of finished or removed items are deleted.
const MAX_LOCAL_ROUTE_BYTES_TOTAL: usize = 16 * 1024 * 1024;
/// bound: object -- the size of one item; nothing accumulates.
const MAX_LOCAL_ROUTE_GUARD_BYTES: usize = HUB_CARD_NETWORK_BODY_BYTES + 16 * 1024;
const PREPARED_LOCAL_ROUTE_DOMAIN: &str = "hub.prepared-local-mailbox-route.v1";
const TRUSTED_MANIFEST_GLOBAL_STATE_KEY: &[u8] = b"global";

#[derive(Clone)]
struct RouteAuthority {
    manifest: DeviceManifest,
    reachable: BTreeSet<GovernanceOpId>,
    /// The manifest's heads were pruned below the governance's base checkpoint: it is an
    /// ancestor of every manifest at or above the base, and its closure is no longer held.
    below_base: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LocalRouteRawGuard {
    key: Vec<u8>,
    expected: Option<Vec<u8>>,
    proposed: Option<Vec<u8>>,
}

#[derive(Clone, Debug)]
/// Opaque live-card transaction state; only checked authority and row guards permit application.
pub(crate) struct PreparedLocalRouteMutation {
    account_id: AccountId,
    outcome: HubCardPutOutcome,
    governance_frontier: LocalRouteRawGuard,
    manifest_record: LocalRouteRawGuard,
    manifest_account_state: LocalRouteRawGuard,
    manifest_global_state: LocalRouteRawGuard,
    route: LocalRouteRawGuard,

    hub_card_descriptor: LocalRouteRawGuard,
    hub_card_revision: LocalRouteRawGuard,
    digest: [u8; 32],
    _seal: PreparedLocalRouteSeal,
}

impl PreparedLocalRouteMutation {
    /// Seal binding the proposed card and every expected authority row.
    pub(crate) const fn digest(&self) -> [u8; 32] {
        self.digest
    }

    /// Whether this exact card replaces the retained local value.
    pub(crate) fn changed(&self) -> bool {
        self.route.expected != self.route.proposed
    }
}

#[derive(Clone, Debug)]
/// Opaque live-card transaction state; only checked authority and row guards permit application.
pub(crate) struct PreparedLocalRouteRemoval {
    account_id: AccountId,
    route: LocalRouteRawGuard,

    hub_card_revision: LocalRouteRawGuard,
    digest: [u8; 32],
    _seal: PreparedLocalRouteRemovalSeal,
}

impl PreparedLocalRouteRemoval {
    /// Seal binding exact expected card bytes and the descriptor revision.
    pub(crate) const fn digest(&self) -> [u8; 32] {
        self.digest
    }

    /// Whether a local card is present and will be removed.
    pub(crate) fn changed(&self) -> bool {
        self.route.expected.is_some()
    }
}

#[derive(Clone, Debug)]
/// Opaque live-card transaction state; only checked authority and row guards permit application.
pub(crate) struct PreparedConflictedLocalRouteRemoval {
    removal: PreparedLocalRouteRemoval,
    conflicted_card: HubCard,
    governance_frontier: LocalRouteRawGuard,
    manifest_record: LocalRouteRawGuard,
    manifest_account_state: LocalRouteRawGuard,
    manifest_global_state: LocalRouteRawGuard,
    digest: [u8; 32],
    _seal: PreparedConflictedLocalRouteRemovalSeal,
}

impl PreparedConflictedLocalRouteRemoval {
    /// Seal binding the conflicting card to the verified authority snapshot.
    pub(crate) const fn digest(&self) -> [u8; 32] {
        self.digest
    }
}

#[derive(Clone, Debug)]
struct PreparedLocalRouteRemovalSeal;

#[derive(Clone, Debug)]
struct PreparedConflictedLocalRouteRemovalSeal;

/// Opaque live-card transaction state; only checked authority and row guards permit application.
pub(crate) struct CheckedLocalRouteRemoval<'prepared, 'write> {
    prepared: &'prepared PreparedLocalRouteRemoval,
    write: &'write redb::WriteTransaction,
}

/// Opaque live-card transaction state; only checked authority and row guards permit application.
pub(crate) struct CheckedConflictedLocalRouteRemoval<'prepared, 'write> {
    prepared: &'prepared PreparedConflictedLocalRouteRemoval,
    write: &'write redb::WriteTransaction,
}

#[derive(Clone, Debug)]
struct PreparedLocalRouteSeal;

/// Opaque live-card transaction state; only checked authority and row guards permit application.
pub(crate) struct CheckedLocalRouteMutation<'prepared, 'write> {
    prepared: &'prepared PreparedLocalRouteMutation,
    write: &'write redb::WriteTransaction,
}

#[cfg(test)]
mod tests;
