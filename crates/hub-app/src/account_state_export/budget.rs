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
    let operations = std::mem::take(&mut snapshot.account_carry).into_inner();
    // Rule H (AP-5): the applied checkpoint and every covered head it names are the evidence a
    // restored device needs to re-validate the rotation, so their groups are kept first. The
    // applied id is always required, also when its operation is absent or undecodable: the
    // final check then clears it instead of keeping an id the carry cannot back.
    let mut required: BTreeSet<_> = snapshot.applied_checkpoint.into_iter().collect();
    if let Some(checkpoint) = operations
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
    {
        required.extend(
            checkpoint
                .covered
                .as_slice()
                .iter()
                .map(|head| head.operation_id),
        );
    }
    let mut groups = BTreeMap::new();
    for operation in operations {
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
    // Rule H (AP-5): the checkpoint is useless without every head operation it covers, so a
    // budget that drops any required group also drops the applied checkpoint.
    let kept_ids: BTreeSet<_> = kept.iter().map(|op| op.unsigned.operation_id).collect();
    if !required
        .iter()
        .all(|operation_id| kept_ids.contains(operation_id))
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use hub_core::{
        bounded::BoundedBytes,
        domain::{
            AccountCheckpoint, AccountCheckpointCoveredHead, AccountOperationPayload,
            OperationCausalParents,
        },
        governance::{
            DomainOperationPayload, OperationIdBody, SignedOp, SignedOpUnsigned,
            derive_operation_id,
        },
        ids::{AccountId, DeviceId, DocumentId, ManifestId, OperationId, ScopeId},
        wire::{AccountOperationKind, DeviceOperationKind, Ed25519Signature},
    };

    fn signed_op(
        account_id: AccountId,
        document_id: DocumentId,
        author_device_id: DeviceId,
        source_seq: u64,
        payload: Vec<u8>,
        created_at_ms: u64,
    ) -> SignedOp {
        let id_body = OperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            scope_id: ScopeId::from_bytes([1; 32]),
            document_id,
            author_device_id,
            author_device_generation: 1,
            author_manifest_id: ManifestId::from_bytes([2; 32]),
            source_seq,
            previous_operation_id: (source_seq > 1).then(|| OperationId::from_bytes([1; 32])),
            created_at_ms,
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: DomainOperationPayload::new(payload).unwrap(),
        };
        let operation_id = derive_operation_id(&id_body).unwrap();
        SignedOp {
            version: WireVersion::new(),
            unsigned: SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id,
                id_body,
            },
            device_signature: Ed25519Signature::from_bytes([3; 64]),
        }
    }

    /// Rule H (AP-5): when the budget keeps the applied checkpoint but drops a covered head's
    /// group, the export must drop the checkpoint too, or a restore cannot re-validate it.
    #[test]
    fn dropping_a_required_head_group_clears_the_applied_checkpoint() {
        let account_id = AccountId::from_bytes([9; 32]);
        let head_document = DocumentId::from_bytes([4; 32]);
        let head_device = DeviceId::from_bytes([5; 32]);
        let head = signed_op(account_id, head_document, head_device, 1, vec![1], 1);
        let head_id = head.unsigned.operation_id;
        let checkpoint = AccountCheckpoint {
            version: WireVersion::new(),
            previous: None,
            covered: BoundedVec::new(vec![AccountCheckpointCoveredHead {
                device_id: head_device,
                device_generation: 1,
                source_seq: 1,
                operation_id: head_id,
            }])
            .unwrap(),
            current_count: 0,
            current_digest: [0; 32],
            ext: Default::default(),
        };
        let checkpoint_payload = AccountOperationPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            operation_kind: AccountOperationKind::ACCOUNT_CHECKPOINT,
            causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
            operation_body: BoundedBytes::new(encode_canonical_body(&checkpoint).unwrap()).unwrap(),
        };
        let checkpoint_op = signed_op(
            account_id,
            DocumentId::from_bytes([6; 32]),
            DeviceId::from_bytes([7; 32]),
            1,
            encode_canonical_body(&checkpoint_payload).unwrap(),
            2,
        );
        let checkpoint_id = checkpoint_op.unsigned.operation_id;
        let mut carry = vec![checkpoint_op, head];
        // Twelve near-maximal operations put the covered head's group past the account budget.
        for seq in 2..14 {
            carry.push(signed_op(
                account_id,
                head_document,
                head_device,
                seq,
                vec![0; hub_core::limits::ACCOUNT_OPERATION_BODY_BYTES - 152],
                seq,
            ));
        }
        let mut snapshot = AccountStateExport {
            version: WireVersion::new(),
            owner: account_id,
            profile: None,
            photo: None,
            contacts: BoundedVec::new(Vec::new()).unwrap(),
            contact_reachability: BoundedVec::new(Vec::new()).unwrap(),
            blocks: BoundedVec::new(Vec::new()).unwrap(),
            spaces: BoundedVec::new(Vec::new()).unwrap(),
            preferences: hub_core::account_state_export::ExportPreferences {
                language: BoundedString::new("en".to_owned()).unwrap(),
                theme: BoundedString::new("dark".to_owned()).unwrap(),
                requests_with_code: None,
                requests_from_spaces: None,
                protect_trusted_friends: None,
                nicknames: BoundedVec::new(Vec::new()).unwrap(),
                spaces: BoundedVec::new(Vec::new()).unwrap(),
                desktop_documents: BoundedVec::new(Vec::new()).unwrap(),
                ext: Default::default(),
            },
            relationships: BoundedVec::new(Vec::new()).unwrap(),
            account_carry: BoundedVec::new(carry).unwrap(),
            applied_checkpoint: Some(checkpoint_id),
            omitted: Default::default(),
            origin_descriptors: BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        };

        account_carry(&mut snapshot).unwrap();

        assert!(
            snapshot
                .account_carry
                .as_slice()
                .iter()
                .any(|operation| operation.unsigned.operation_id == checkpoint_id),
            "the checkpoint's own group fits"
        );
        assert!(
            !snapshot
                .account_carry
                .as_slice()
                .iter()
                .any(|operation| operation.unsigned.operation_id == head_id),
            "the covered head's group was dropped"
        );
        assert_eq!(
            snapshot.applied_checkpoint, None,
            "a dropped head group clears the applied checkpoint"
        );

        // An applied id whose operation the carry never held is cleared the same way.
        snapshot.applied_checkpoint = Some(OperationId::from_bytes([0xab; 32]));
        account_carry(&mut snapshot).unwrap();
        assert_eq!(
            snapshot.applied_checkpoint, None,
            "a missing applied checkpoint operation clears the applied checkpoint"
        );
    }
}
