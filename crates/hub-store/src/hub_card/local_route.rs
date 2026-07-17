use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    governance::RootGovernanceEnvelope,
    hub_card::HubCard,
    ids::{AccountId, GovernanceOpId},
    limits::{DEFAULT_MAILBOX_COPY_TTL_MS, HUB_CARD_NETWORK_BODY_BYTES},
    manifest::DeviceManifest,
};
use redb::{ReadableDatabase, ReadableTable};

use crate::{StoreError, governance, manifest, schema};

use super::{
    HubCardPutOutcome, HubCardStoreError, MailboxGraceRouteSnapshot, audit_table, card_authority,
    current_snapshot, decode_value, encode_value, grace, same_mailbox_service,
};

const GRACE_VALUE_VERSION: u16 = 1;
const GRACE_HEADER_BYTES: usize = 2 + 8 + 8 + 4;
const MAX_LOCAL_ROUTES_TOTAL: usize = 64;
const MAX_LOCAL_ROUTE_BYTES_TOTAL: usize = 16 * 1024 * 1024;

#[derive(Clone)]
struct StoredGraceRoute {
    card: HubCard,
    expires_at_ms: u64,
}

#[derive(Clone)]
struct RouteAuthority {
    manifest: DeviceManifest,
    reachable: BTreeSet<GovernanceOpId>,
}

enum GraceSource {
    Local,
    Legacy,
}

pub(crate) fn put_refresh_route_in_write(
    write: &redb::WriteTransaction,
    target_manifest: &DeviceManifest,
    card: &HubCard,
    now_ms: u64,
) -> Result<HubCardPutOutcome, HubCardStoreError> {
    if card.unsigned.inline_manifest_proof.is_some()
        || card.unsigned.account_id != target_manifest.id_body.account_id
        || card.unsigned.manifest_id != target_manifest.manifest_id
        || card.unsigned.manifest_generation != target_manifest.id_body.generation
    {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    hub_crypto::verify_hub_card(card, target_manifest)?;

    let account_id = card.unsigned.account_id;
    let local_routes = {
        let table = write
            .open_table(schema::LOCAL_MAILBOX_ROUTES)
            .map_err(StoreError::from)?;
        audit_routes(&table)?
    };
    let current_local = local_routes.get(&account_id).cloned();
    let current_legacy = if current_local.is_none() {
        let table = write
            .open_table(schema::HUB_CARDS)
            .map_err(StoreError::from)?;
        let audit = audit_table(&table)?;
        audit
            .accounts
            .get(&account_id)
            .map(|cards| current_snapshot(account_id, cards))
            .transpose()?
            .and_then(|snapshot| snapshot.cards().first().cloned())
    } else {
        None
    };
    let previous = current_local.as_ref().or(current_legacy.as_ref());

    let canonical = hub_core::codec::encode_canonical_body(card)?;
    let encoded = encode_value(&canonical)?;
    if current_local
        .as_ref()
        .is_some_and(|current| current == card)
    {
        return Ok(HubCardPutOutcome::AlreadyPresent);
    }

    if let Some(previous) = previous {
        validate_transition(write, previous, card)?;
    }

    let existing_grace = load_active_grace(write, account_id, now_ms)?;
    let mut grace_to_store = None;
    if let Some(previous) = previous
        && !same_mailbox_service(previous, card)
    {
        if previous.unsigned.mailbox_inbox_id != card.unsigned.mailbox_inbox_id
            || previous.unsigned.friend_submission_secret != card.unsigned.friend_submission_secret
        {
            return Err(HubCardStoreError::GraceCapabilityMismatch);
        }
        if let Some((active, _)) = &existing_grace
            && !same_mailbox_service(&active.card, card)
        {
            return Err(HubCardStoreError::GraceRotationInProgress);
        }
        grace_to_store = Some(previous.clone());
    }

    {
        let mut table = write
            .open_table(schema::LOCAL_MAILBOX_ROUTES)
            .map_err(StoreError::from)?;
        table
            .insert(account_id.as_bytes().as_slice(), encoded.as_slice())
            .map_err(StoreError::from)?;
        audit_routes(&table)?;
    }
    if let Some(previous) = grace_to_store {
        let encoded = encode_grace(&previous, now_ms)?;
        let mut table = write
            .open_table(schema::LOCAL_MAILBOX_ROUTE_GRACE)
            .map_err(StoreError::from)?;
        table
            .insert(account_id.as_bytes().as_slice(), encoded.as_slice())
            .map_err(StoreError::from)?;
        audit_grace(&table)?;
    }
    exact_authority_in_write(write, card)?;
    Ok(if previous.is_some() {
        HubCardPutOutcome::Updated
    } else {
        HubCardPutOutcome::Inserted
    })
}

pub(super) fn current_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<Option<HubCard>, HubCardStoreError> {
    let route = {
        let table = write
            .open_table(schema::LOCAL_MAILBOX_ROUTES)
            .map_err(StoreError::from)?;
        audit_routes(&table)?.get(&account_id).cloned()
    };
    if let Some(card) = &route {
        exact_authority_in_write(write, card)?;
    }
    Ok(route)
}

pub(super) fn stored_card<T>(
    table: &T,
    account_id: AccountId,
) -> Result<Option<HubCard>, HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    Ok(audit_routes(table)?.get(&account_id).cloned())
}

pub(super) fn grace_in_write(
    write: &redb::WriteTransaction,
    current: &HubCard,
    now_ms: u64,
) -> Result<Option<MailboxGraceRouteSnapshot>, HubCardStoreError> {
    let account_id = current.unsigned.account_id;
    let stored = load_active_grace(write, account_id, now_ms)?;
    let Some((stored, source)) = stored else {
        return Ok(None);
    };
    validate_grace_relation_in_write(write, current, &stored.card)?;
    if stored.expires_at_ms <= now_ms {
        let definition = match source {
            GraceSource::Local => schema::LOCAL_MAILBOX_ROUTE_GRACE,
            GraceSource::Legacy => schema::MAILBOX_ROUTE_GRACE,
        };
        write
            .open_table(definition)
            .map_err(StoreError::from)?
            .remove(account_id.as_bytes().as_slice())
            .map_err(StoreError::from)?;
        return Ok(None);
    }
    Ok(Some(MailboxGraceRouteSnapshot {
        card: stored.card,
        expires_at_ms: stored.expires_at_ms,
    }))
}

pub(super) fn remove_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<(), HubCardStoreError> {
    write
        .open_table(schema::LOCAL_MAILBOX_ROUTES)
        .map_err(StoreError::from)?
        .remove(account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?;
    write
        .open_table(schema::LOCAL_MAILBOX_ROUTE_GRACE)
        .map_err(StoreError::from)?
        .remove(account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}

fn validate_transition(
    write: &redb::WriteTransaction,
    previous: &HubCard,
    proposed: &HubCard,
) -> Result<(), HubCardStoreError> {
    if proposed.unsigned.rotation_epoch < previous.unsigned.rotation_epoch {
        return Err(HubCardStoreError::RotationEpochRollback {
            installed: previous.unsigned.rotation_epoch,
            proposed: proposed.unsigned.rotation_epoch,
        });
    }
    if proposed.unsigned.rotation_epoch == previous.unsigned.rotation_epoch
        && !same_account_route(previous, proposed)
    {
        return Err(HubCardStoreError::RotationEpochConflicted {
            epoch: proposed.unsigned.rotation_epoch,
        });
    }
    let previous = authority_in_write(write, previous, false)?;
    let proposed = exact_authority_in_write(write, proposed)?;
    match manifest_relation(&previous, &proposed) {
        super::state::ManifestRelation::Same | super::state::ManifestRelation::ExistingAncestor => {
            Ok(())
        }
        super::state::ManifestRelation::ProposedAncestor => {
            Err(HubCardStoreError::ManifestLineageRollback)
        }
        super::state::ManifestRelation::Incomparable => {
            Err(HubCardStoreError::ManifestLineageConflicted)
        }
    }
}

fn validate_grace_relation_in_write(
    write: &redb::WriteTransaction,
    current: &HubCard,
    grace_card: &HubCard,
) -> Result<(), HubCardStoreError> {
    validate_grace_shape(current, grace_card)?;
    let current = exact_authority_in_write(write, current)?;
    let grace = authority_in_write(write, grace_card, false)?;
    if !matches!(
        manifest_relation(&grace, &current),
        super::state::ManifestRelation::Same | super::state::ManifestRelation::ExistingAncestor
    ) {
        return Err(HubCardStoreError::Corrupt(
            "local mailbox grace authority does not precede current authority",
        ));
    }
    Ok(())
}

fn validate_grace_shape(current: &HubCard, grace_card: &HubCard) -> Result<(), HubCardStoreError> {
    if current.unsigned.account_id != grace_card.unsigned.account_id
        || current.unsigned.mailbox_inbox_id != grace_card.unsigned.mailbox_inbox_id
        || current.unsigned.friend_submission_secret != grace_card.unsigned.friend_submission_secret
        || current.unsigned.rotation_epoch <= grace_card.unsigned.rotation_epoch
        || same_mailbox_service(current, grace_card)
    {
        return Err(HubCardStoreError::Corrupt(
            "local mailbox grace route does not precede current route",
        ));
    }
    Ok(())
}

fn same_account_route(left: &HubCard, right: &HubCard) -> bool {
    left.unsigned.mailbox_service_endpoint_id == right.unsigned.mailbox_service_endpoint_id
        && left.unsigned.mailbox_service_direct_addresses
            == right.unsigned.mailbox_service_direct_addresses
        && left.unsigned.mailbox_service_relay_urls == right.unsigned.mailbox_service_relay_urls
        && left.unsigned.mailbox_inbox_id == right.unsigned.mailbox_inbox_id
        && left.unsigned.friend_submission_secret == right.unsigned.friend_submission_secret
}

fn manifest_relation(
    existing: &RouteAuthority,
    proposed: &RouteAuthority,
) -> super::state::ManifestRelation {
    if existing.manifest.manifest_id == proposed.manifest.manifest_id {
        return super::state::ManifestRelation::Same;
    }
    let existing_is_ancestor = existing
        .manifest
        .id_body
        .governance_heads
        .as_slice()
        .iter()
        .all(|head| proposed.reachable.contains(head));
    let proposed_is_ancestor = proposed
        .manifest
        .id_body
        .governance_heads
        .as_slice()
        .iter()
        .all(|head| existing.reachable.contains(head));
    match (existing_is_ancestor, proposed_is_ancestor) {
        (true, false) => super::state::ManifestRelation::ExistingAncestor,
        (false, true) => super::state::ManifestRelation::ProposedAncestor,
        (true, true) => super::state::ManifestRelation::Same,
        (false, false) => super::state::ManifestRelation::Incomparable,
    }
}

fn exact_authority_in_write(
    write: &redb::WriteTransaction,
    card: &HubCard,
) -> Result<RouteAuthority, HubCardStoreError> {
    let manifest = manifest::trusted_manifest_in_write(
        write,
        card.unsigned.account_id,
        card.unsigned.manifest_id,
    )?
    .ok_or(HubCardStoreError::AuthorityMismatch)?;
    hub_crypto::verify_hub_card(card, &manifest)?;
    let governance = governance::snapshot_in_write(write, card.unsigned.account_id)?;
    authority_from_governance(manifest, &governance.operations)
}

fn authority_in_write(
    write: &redb::WriteTransaction,
    card: &HubCard,
    require_trusted: bool,
) -> Result<RouteAuthority, HubCardStoreError> {
    match exact_authority_in_write(write, card) {
        Ok(authority) => Ok(authority),
        Err(error) if require_trusted => Err(error),
        Err(_) => authority_from_inline(card).ok_or(HubCardStoreError::AuthorityMismatch),
    }
}

fn exact_authority_in_read(
    read: &redb::ReadTransaction,
    card: &HubCard,
) -> Result<RouteAuthority, HubCardStoreError> {
    let manifest = manifest::trusted_manifest_in_read(
        read,
        card.unsigned.account_id,
        card.unsigned.manifest_id,
    )?
    .ok_or(HubCardStoreError::AuthorityMismatch)?;
    hub_crypto::verify_hub_card(card, &manifest)?;
    let governance = governance::snapshot_in_read(read, card.unsigned.account_id)?;
    authority_from_governance(manifest, &governance.operations)
}

fn authority_in_read(
    read: &redb::ReadTransaction,
    card: &HubCard,
) -> Result<RouteAuthority, HubCardStoreError> {
    exact_authority_in_read(read, card)
        .or_else(|_| authority_from_inline(card).ok_or(HubCardStoreError::AuthorityMismatch))
}

fn authority_from_inline(card: &HubCard) -> Option<RouteAuthority> {
    let authority = card_authority(card)?;
    Some(RouteAuthority {
        manifest: authority.manifest,
        reachable: authority.reachable,
    })
}

fn authority_from_governance(
    manifest: DeviceManifest,
    operations: &[RootGovernanceEnvelope],
) -> Result<RouteAuthority, HubCardStoreError> {
    let operations = operations
        .iter()
        .map(|operation| (operation.unsigned.governance_op_id, operation))
        .collect::<BTreeMap<_, _>>();
    let mut pending = manifest.id_body.governance_heads.as_slice().to_vec();
    let mut reachable = BTreeSet::new();
    while let Some(operation_id) = pending.pop() {
        if !reachable.insert(operation_id) {
            continue;
        }
        let operation = operations
            .get(&operation_id)
            .ok_or(HubCardStoreError::AuthorityMismatch)?;
        pending.extend(operation.unsigned.id_body.parents.as_slice());
    }
    Ok(RouteAuthority {
        manifest,
        reachable,
    })
}

fn load_active_grace(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    now_ms: u64,
) -> Result<Option<(StoredGraceRoute, GraceSource)>, HubCardStoreError> {
    let local = {
        let table = write
            .open_table(schema::LOCAL_MAILBOX_ROUTE_GRACE)
            .map_err(StoreError::from)?;
        audit_grace(&table)?.get(&account_id).cloned()
    };
    if let Some(local) = local {
        if local.expires_at_ms > now_ms {
            return Ok(Some((local, GraceSource::Local)));
        }
        write
            .open_table(schema::LOCAL_MAILBOX_ROUTE_GRACE)
            .map_err(StoreError::from)?
            .remove(account_id.as_bytes().as_slice())
            .map_err(StoreError::from)?;
    }
    let legacy = {
        let table = write
            .open_table(schema::MAILBOX_ROUTE_GRACE)
            .map_err(StoreError::from)?;
        grace::audit(&table)?.get(&account_id).cloned()
    };
    let Some(legacy) = legacy else {
        return Ok(None);
    };
    if legacy.expires_at_ms <= now_ms {
        write
            .open_table(schema::MAILBOX_ROUTE_GRACE)
            .map_err(StoreError::from)?
            .remove(account_id.as_bytes().as_slice())
            .map_err(StoreError::from)?;
        return Ok(None);
    }
    Ok(Some((
        StoredGraceRoute {
            card: legacy.card,
            expires_at_ms: legacy.expires_at_ms,
        },
        GraceSource::Legacy,
    )))
}

fn audit_routes<T>(table: &T) -> Result<BTreeMap<AccountId, HubCard>, HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    validate_table_bounds(table)?;
    let mut routes = BTreeMap::new();
    for entry in table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let account_id = decode_account_key(key.value())?;
        let card = decode_value(value.value())?;
        if card.unsigned.account_id != account_id || card.unsigned.inline_manifest_proof.is_some() {
            return Err(HubCardStoreError::Corrupt(
                "local mailbox route authority layout is invalid",
            ));
        }
        if routes.insert(account_id, card).is_some() {
            return Err(HubCardStoreError::Corrupt(
                "local mailbox route account is duplicated",
            ));
        }
    }
    Ok(routes)
}

fn audit_grace<T>(table: &T) -> Result<BTreeMap<AccountId, StoredGraceRoute>, HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    validate_table_bounds(table)?;
    let mut routes = BTreeMap::new();
    for entry in table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let account_id = decode_account_key(key.value())?;
        let route = decode_grace(account_id, value.value())?;
        if routes.insert(account_id, route).is_some() {
            return Err(HubCardStoreError::Corrupt(
                "local mailbox grace account is duplicated",
            ));
        }
    }
    Ok(routes)
}

fn validate_table_bounds<T>(table: &T) -> Result<(), HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    if usize::try_from(table.len().map_err(StoreError::from)?).unwrap_or(usize::MAX)
        > MAX_LOCAL_ROUTES_TOTAL
    {
        return Err(HubCardStoreError::LocalRouteQuotaExceeded);
    }
    let mut bytes = 0_usize;
    for entry in table.iter().map_err(StoreError::from)? {
        let (_, value) = entry.map_err(StoreError::from)?;
        bytes = bytes
            .checked_add(value.value().len())
            .ok_or(HubCardStoreError::LocalRouteByteQuotaExceeded)?;
        if bytes > MAX_LOCAL_ROUTE_BYTES_TOTAL {
            return Err(HubCardStoreError::LocalRouteByteQuotaExceeded);
        }
    }
    Ok(())
}

fn decode_account_key(key: &[u8]) -> Result<AccountId, HubCardStoreError> {
    Ok(AccountId::from_bytes(key.try_into().map_err(|_| {
        HubCardStoreError::Corrupt("local mailbox route key is invalid")
    })?))
}

fn encode_grace(card: &HubCard, started_at_ms: u64) -> Result<Vec<u8>, HubCardStoreError> {
    let expires_at_ms = started_at_ms
        .checked_add(DEFAULT_MAILBOX_COPY_TTL_MS)
        .ok_or(HubCardStoreError::GraceExpiryOverflow)?;
    let canonical = hub_core::codec::encode_canonical_body(card)?;
    let encoded_card = encode_value(&canonical)?;
    let length = u32::try_from(encoded_card.len()).map_err(|_| HubCardStoreError::InvalidCard)?;
    let mut encoded = Vec::with_capacity(GRACE_HEADER_BYTES + encoded_card.len());
    encoded.extend_from_slice(&GRACE_VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&started_at_ms.to_be_bytes());
    encoded.extend_from_slice(&expires_at_ms.to_be_bytes());
    encoded.extend_from_slice(&length.to_be_bytes());
    encoded.extend_from_slice(&encoded_card);
    Ok(encoded)
}

fn decode_grace(
    account_id: AccountId,
    encoded: &[u8],
) -> Result<StoredGraceRoute, HubCardStoreError> {
    if encoded.len() < GRACE_HEADER_BYTES {
        return Err(HubCardStoreError::Corrupt(
            "local mailbox grace value is truncated",
        ));
    }
    if u16::from_be_bytes(encoded[..2].try_into().expect("fixed version")) != GRACE_VALUE_VERSION {
        return Err(HubCardStoreError::Corrupt(
            "local mailbox grace value version is unsupported",
        ));
    }
    let started_at_ms = u64::from_be_bytes(encoded[2..10].try_into().expect("fixed start"));
    let expires_at_ms = u64::from_be_bytes(encoded[10..18].try_into().expect("fixed expiry"));
    if started_at_ms.checked_add(DEFAULT_MAILBOX_COPY_TTL_MS) != Some(expires_at_ms) {
        return Err(HubCardStoreError::Corrupt(
            "local mailbox grace expiry is invalid",
        ));
    }
    let declared = u32::from_be_bytes(encoded[18..22].try_into().expect("fixed length")) as usize;
    if declared > HUB_CARD_NETWORK_BODY_BYTES + 6 || declared != encoded.len() - GRACE_HEADER_BYTES
    {
        return Err(HubCardStoreError::Corrupt(
            "local mailbox grace length is invalid",
        ));
    }
    let card = decode_value(&encoded[GRACE_HEADER_BYTES..])?;
    if card.unsigned.account_id != account_id {
        return Err(HubCardStoreError::Corrupt(
            "local mailbox grace account is invalid",
        ));
    }
    Ok(StoredGraceRoute {
        card,
        expires_at_ms,
    })
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), crate::StoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let routes = {
        let table = read
            .open_table(schema::LOCAL_MAILBOX_ROUTES)
            .map_err(StoreError::from)?;
        audit_routes(&table)
            .map_err(|_| StoreError::Corrupt("local mailbox route startup audit failed"))?
    };
    let local_grace = {
        let table = read
            .open_table(schema::LOCAL_MAILBOX_ROUTE_GRACE)
            .map_err(StoreError::from)?;
        audit_grace(&table)
            .map_err(|_| StoreError::Corrupt("local mailbox grace startup audit failed"))?
    };
    for (account_id, card) in &routes {
        exact_authority_in_read(&read, card)
            .map_err(|_| StoreError::Corrupt("local mailbox route authority audit failed"))?;
        if let Some(grace_card) = local_grace.get(account_id) {
            validate_grace_shape(card, &grace_card.card)
                .map_err(|_| StoreError::Corrupt("local mailbox grace relation is invalid"))?;
            let current = exact_authority_in_read(&read, card)
                .map_err(|_| StoreError::Corrupt("local mailbox route authority audit failed"))?;
            let grace = authority_in_read(&read, &grace_card.card)
                .map_err(|_| StoreError::Corrupt("local mailbox grace authority is invalid"))?;
            if !matches!(
                manifest_relation(&grace, &current),
                super::state::ManifestRelation::Same
                    | super::state::ManifestRelation::ExistingAncestor
            ) {
                return Err(StoreError::Corrupt(
                    "local mailbox grace authority relation is invalid",
                ));
            }
        }
    }
    if local_grace
        .keys()
        .any(|account| !routes.contains_key(account))
    {
        return Err(StoreError::Corrupt(
            "local mailbox grace has no current route",
        ));
    }
    Ok(())
}
