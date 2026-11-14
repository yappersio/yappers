//! Fixed allocations keep the recovery list independent of optional signed carry.
use super::*;
use hub_core::{
    codec::decode_canonical_body,
    domain::{AccountCheckpoint, AccountOperationPayload},
};
use serde::Serialize;
use std::cmp::Reverse;

pub(crate) const RELATIONSHIP_BYTES: usize = 512 * 1024;
const ACCOUNT_BYTES: usize = 512 * 1024;
const PREFERENCE_BYTES: usize = 128 * 1024;
const METADATA_BYTES: usize = 256 * 1024;

fn size(value: &impl Serialize) -> Result<usize, AccountStateExportError> {
    postcard::experimental::serialized_size(value).map_err(|_| AccountStateExportError::Snapshot)
}

fn retain<T: Serialize, const N: usize>(
    values: &mut BoundedVec<T, N>,
    left: &mut usize,
) -> Result<u32, AccountStateExportError> {
    let before = values.len();
    let mut kept = Vec::new();
    for value in std::mem::take(values).into_inner() {
        let bytes = size(&value)?;
        if bytes <= *left {
            *left -= bytes;
            kept.push(value);
        }
    }
    let omitted = (before - kept.len()) as u32;
    *values = BoundedVec::new(kept).map_err(|_| AccountStateExportError::Snapshot)?;
    Ok(omitted)
}

pub(crate) fn fit(
    snapshot: &mut AccountStateExport,
    activity: &BTreeMap<hub_core::ids::AccountId, u64>,
) -> Result<(), AccountStateExportError> {
    let mut relationships = std::mem::take(&mut snapshot.relationships).into_inner();
    relationships.sort_by_key(|pair| {
        (
            Reverse(
                activity
                    .get(&pair.descriptor.peer_account)
                    .copied()
                    .unwrap_or(0),
            ),
            pair.descriptor.peer_account,
        )
    });
    snapshot.relationships =
        BoundedVec::new(relationships).map_err(|_| AccountStateExportError::Snapshot)?;
    let mut relationship_left = RELATIONSHIP_BYTES;
    retain(&mut snapshot.relationships, &mut relationship_left)?;
    let mut relationships = std::mem::take(&mut snapshot.relationships).into_inner();
    relationships.sort_by_key(|pair| pair.descriptor.peer_account);
    snapshot.relationships =
        BoundedVec::new(relationships).map_err(|_| AccountStateExportError::Snapshot)?;
    // Route hints are advisory. Two independently addressable devices fit even at 4,096 peers.
    let mut routes = std::mem::take(&mut snapshot.contact_reachability).into_inner();
    for route in &mut routes {
        let mut endpoints = std::mem::take(&mut route.endpoints).into_inner();
        endpoints.truncate(2);
        route.endpoints =
            BoundedVec::new(endpoints).map_err(|_| AccountStateExportError::Snapshot)?;
    }
    snapshot.contact_reachability =
        BoundedVec::new(routes).map_err(|_| AccountStateExportError::Snapshot)?;
    snapshot.omitted.metadata += contact_names(snapshot, activity)?;
    if size(snapshot)? <= hub_core::account_state_export::MAX_ACCOUNT_STATE_EXPORT_BYTES {
        return Ok(());
    }
    let mut left = PREFERENCE_BYTES;
    let preferences = &mut snapshot.preferences;
    left -= size(&preferences.language)? + size(&preferences.theme)? + 32;
    // Names and per-Space choices precede optional desktop documents.
    snapshot.omitted.preferences += retain(&mut preferences.nicknames, &mut left)?;
    snapshot.omitted.preferences += retain(&mut preferences.spaces, &mut left)?;
    snapshot.omitted.preferences += retain(&mut preferences.desktop_documents, &mut left)?;
    if size(snapshot)? <= hub_core::account_state_export::MAX_ACCOUNT_STATE_EXPORT_BYTES {
        return Ok(());
    }
    account_carry(snapshot)?;
    if size(snapshot)? <= hub_core::account_state_export::MAX_ACCOUNT_STATE_EXPORT_BYTES {
        return Ok(());
    }
    let mut left = METADATA_BYTES;
    snapshot.omitted.metadata += retain(&mut snapshot.spaces, &mut left)?;
    snapshot.omitted.metadata += retain(&mut snapshot.origin_descriptors, &mut left)?;
    if size(&snapshot.profile)? + size(&snapshot.photo)? <= left {
        left -= size(&snapshot.profile)? + size(&snapshot.photo)?;
    } else {
        snapshot.omitted.metadata += u32::from(snapshot.profile.take().is_some());
        snapshot.photo = None;
    }
    snapshot.omitted.metadata += retain(&mut snapshot.blocks, &mut left)?;
    if size(snapshot)? > hub_core::account_state_export::MAX_ACCOUNT_STATE_EXPORT_BYTES {
        // Names are display data the friends' cards bring back: the last thing kept.
        snapshot.omitted.metadata += snapshot
            .ext
            .contact_names
            .take()
            .map_or(0, |names| names.len() as u32);
    }
    Ok(())
}

/// #181: friends' names within [`MAX_EXPORT_CONTACT_NAME_BYTES`], the most recently active
/// friends first; how many were left out.
fn contact_names(
    snapshot: &mut AccountStateExport,
    activity: &BTreeMap<hub_core::ids::AccountId, u64>,
) -> Result<u32, AccountStateExportError> {
    let Some(names) = snapshot.ext.contact_names.take() else {
        return Ok(0);
    };
    let mut names = names.into_inner();
    names.sort_by_key(|name| {
        (
            Reverse(activity.get(&name.account_id).copied().unwrap_or(0)),
            name.account_id,
        )
    });
    // The region's own framing: field number, value length, list length.
    let mut left = hub_core::account_state_export::MAX_EXPORT_CONTACT_NAME_BYTES - 16;
    let before = names.len();
    let mut kept = Vec::new();
    for name in names {
        let bytes = size(&name)?;
        if bytes <= left {
            left -= bytes;
            kept.push(name);
        }
    }
    let omitted = (before - kept.len()) as u32;
    let mut names = kept;
    names.sort_by_key(|name| name.account_id);
    snapshot.ext.contact_names = (!names.is_empty())
        .then(|| BoundedVec::new(names))
        .transpose()
        .map_err(|_| AccountStateExportError::Snapshot)?;
    Ok(omitted)
}

fn account_carry(snapshot: &mut AccountStateExport) -> Result<(), AccountStateExportError> {
    let before = snapshot.account_carry.len();
    let mut groups = BTreeMap::new();
    for operation in std::mem::take(&mut snapshot.account_carry).into_inner() {
        let body = &operation.unsigned.id_body;
        groups
            .entry((
                body.document_id,
                body.author_device_id,
                body.author_device_generation,
            ))
            .or_insert_with(Vec::new)
            .push(operation);
    }
    // Rule H (AP-5): the applied checkpoint and every covered head it names are the evidence a
    // restored device needs to re-validate the rotation, so their groups are kept first.
    let required: BTreeSet<_> = snapshot
        .account_carry
        .as_slice()
        .iter()
        .find(|operation| Some(operation.unsigned.operation_id) == snapshot.applied_checkpoint)
        .and_then(|operation| {
            decode_canonical_body::<AccountOperationPayload>(
                operation.unsigned.id_body.payload.as_slice(),
            )
            .ok()
        })
        .and_then(|payload| {
            decode_canonical_body::<AccountCheckpoint>(payload.operation_body.as_slice()).ok()
        })
        .map(|checkpoint| {
            checkpoint
                .covered
                .as_slice()
                .iter()
                .map(|head| head.operation_id)
                .chain(snapshot.applied_checkpoint)
                .collect()
        })
        .unwrap_or_default();
    let mut groups: Vec<_> = groups.into_values().collect();
    groups.sort_by_key(|records| {
        (
            !records
                .iter()
                .any(|op| required.contains(&op.unsigned.operation_id)),
            Reverse(
                records
                    .iter()
                    .map(|op| op.unsigned.id_body.created_at_ms)
                    .max()
                    .unwrap_or(0),
            ),
        )
    });
    let mut left = ACCOUNT_BYTES;
    let mut kept = Vec::new();
    for records in groups {
        let bytes = size(&records)?;
        if bytes <= left {
            left -= bytes;
            kept.extend(records);
        }
    }
    kept.sort_by_key(|op| op.unsigned.operation_id);
    snapshot.omitted.account_records += (before - kept.len()) as u32;
    if !kept
        .iter()
        .any(|op| Some(op.unsigned.operation_id) == snapshot.applied_checkpoint)
    {
        snapshot.applied_checkpoint = None;
    }
    let documents: std::collections::BTreeSet<_> = kept
        .iter()
        .map(|op| op.unsigned.id_body.document_id)
        .collect();
    let origins = std::mem::take(&mut snapshot.origin_descriptors)
        .into_inner()
        .into_iter()
        .filter(|body| {
            hub_core::governance::derive_document_id(body).is_ok_and(|id| documents.contains(&id))
        })
        .collect();
    snapshot.origin_descriptors =
        BoundedVec::new(origins).map_err(|_| AccountStateExportError::Snapshot)?;
    snapshot.account_carry =
        BoundedVec::new(kept).map_err(|_| AccountStateExportError::Snapshot)?;
    Ok(())
}
