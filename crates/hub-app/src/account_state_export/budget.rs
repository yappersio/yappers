//! Fixed allocations keep the recovery list independent of optional signed carry.
use super::*;
use hub_core::account_backup_buddy::SignedBackupTrust;
use hub_core::{
    codec::decode_canonical_body,
    domain::{AccountCheckpoint, AccountOperationPayload},
};
use serde::Serialize;

/// Stable fixed-width byte ordering for canonical owner lists and their priorities.
pub(crate) fn radix_order<T, const N: usize>(values: &mut Vec<T>, key: impl Fn(&T) -> [u8; N]) {
    if values.len() < 2 {
        return;
    }
    let keys: Vec<_> = values.iter().map(key).collect();
    let mut order: Vec<_> = (0..values.len()).collect();
    let mut scratch = vec![0; values.len()];
    for byte in (0..N).rev() {
        let mut offsets = [0; 256];
        for index in &order {
            offsets[usize::from(keys[*index][byte])] += 1;
        }
        let mut next = 0;
        for offset in &mut offsets {
            let count = *offset;
            *offset = next;
            next += count;
        }
        for index in &order {
            let bucket = &mut offsets[usize::from(keys[*index][byte])];
            scratch[*bucket] = *index;
            *bucket += 1;
        }
        std::mem::swap(&mut order, &mut scratch);
    }
    let mut original: Vec<_> = std::mem::take(values).into_iter().map(Some).collect();
    values.extend(order.into_iter().filter_map(|index| original[index].take()));
}

pub(super) fn peer_priority(peer: hub_core::ids::AccountId, activity: u64) -> [u8; 40] {
    let mut key = [0; 40];
    key[..8].copy_from_slice(&(!activity).to_be_bytes());
    key[8..].copy_from_slice(peer.as_bytes());
    key
}

/// The room the signed friendship history keeps however large the rest of the copy grows.
pub(crate) const RELATIONSHIP_BYTES: usize = 512 * 1024;
/// Slack for the relationship list's own length prefix and the omission count's extension
/// entry when the rest of the copy is measured without the list.
const RELATIONSHIP_FRAMING: usize = 64;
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
    activity: &HashMap<hub_core::ids::AccountId, u64>,
) -> Result<(), AccountStateExportError> {
    let mut relationships = std::mem::take(&mut snapshot.relationships).into_inner();
    prioritize_relationships(&mut relationships, activity);
    // 0.0.3 review B1: the signed friendship history used to be cut to a fixed 512 KiB even
    // when the whole copy fit the envelope, and the cut went unreported. It now takes all the
    // room the rest of the copy leaves (at least its fixed reserve), and what still does not
    // fit is counted in the copy, so the import reports it.
    let others = size(snapshot)?.saturating_add(RELATIONSHIP_FRAMING);
    snapshot.relationships =
        BoundedVec::new(relationships).map_err(|_| AccountStateExportError::Snapshot)?;
    let mut relationship_left = RELATIONSHIP_BYTES
        .max(hub_core::account_state_export::MAX_ACCOUNT_STATE_EXPORT_BYTES.saturating_sub(others));
    let omitted_relationships = snapshot
        .ext
        .omitted_relationships
        .unwrap_or(0)
        .checked_add(retain(&mut snapshot.relationships, &mut relationship_left)?)
        .ok_or(AccountStateExportError::Incomplete)?;
    snapshot.ext.omitted_relationships =
        (omitted_relationships > 0).then_some(omitted_relationships);
    let mut relationships = std::mem::take(&mut snapshot.relationships).into_inner();
    radix_order(&mut relationships, |pair| {
        *pair.descriptor.peer_account.as_bytes()
    });
    snapshot.relationships =
        BoundedVec::new(relationships).map_err(|_| AccountStateExportError::Snapshot)?;
    snapshot.omitted.metadata += contact_names(snapshot, activity)?;
    // Keep every route that fits. If the envelope overflows, retain the two
    // canonical hints per peer and count each discarded endpoint.
    if size(snapshot)? > hub_core::account_state_export::MAX_ACCOUNT_STATE_EXPORT_BYTES {
        let mut routes = std::mem::take(&mut snapshot.contact_reachability).into_inner();
        for route in &mut routes {
            let mut endpoints = std::mem::take(&mut route.endpoints).into_inner();
            snapshot.omitted.metadata = snapshot
                .omitted
                .metadata
                .checked_add(endpoints.len().saturating_sub(2) as u32)
                .ok_or(AccountStateExportError::Incomplete)?;
            endpoints.truncate(2);
            route.endpoints =
                BoundedVec::new(endpoints).map_err(|_| AccountStateExportError::Snapshot)?;
        }
        snapshot.contact_reachability =
            BoundedVec::new(routes).map_err(|_| AccountStateExportError::Snapshot)?;
    }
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
        snapshot.omitted.metadata += u32::from(snapshot.profile.take().is_some())
            + u32::from(snapshot.photo.take().is_some());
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
    snapshot.omitted.metadata += policies(
        snapshot,
        hub_core::account_state_export::MAX_ACCOUNT_STATE_EXPORT_BYTES,
    )?;
    Ok(())
}

pub(super) fn prioritize_relationships(
    relationships: &mut Vec<ExportRelationship>,
    activity: &HashMap<hub_core::ids::AccountId, u64>,
) {
    radix_order(relationships, |pair| {
        let peer = pair.descriptor.peer_account;
        peer_priority(peer, activity.get(&peer).copied().unwrap_or(0))
    });
}

/// BKP-03: the own buddy statements a copy carries, at most one list's worth: every standing
/// grant first, then the newest revocations while room remains (a revocation is what beats a
/// replayed grant), sorted by friend.
pub(crate) fn own_statements(mut statements: Vec<SignedBackupTrust>) -> Vec<SignedBackupTrust> {
    radix_order(&mut statements, |statement| {
        let mut key = [0; 41];
        key[0] = u8::from(!statement.unsigned.granted);
        key[1..].copy_from_slice(&peer_priority(
            statement.unsigned.grantee,
            statement.unsigned.sequence,
        ));
        key
    });
    statements.truncate(hub_core::limits::MAX_RELATIONSHIP_PEERS);
    radix_order(&mut statements, |statement| {
        *statement.unsigned.grantee.as_bytes()
    });
    statements
}

/// BKP-03, the last resort past every other step: the buddy revocations go, then the ignores'
/// times (their contacts stay listed ignored); how many were left out.
fn policies(
    snapshot: &mut AccountStateExport,
    limit: usize,
) -> Result<u32, AccountStateExportError> {
    let mut omitted = 0;
    if size(snapshot)? > limit
        && let Some(statements) = snapshot.ext.buddy_trust.take()
    {
        let before = statements.len();
        let grants: Vec<_> = statements
            .into_inner()
            .into_iter()
            .filter(|statement| statement.unsigned.granted)
            .collect();
        omitted += (before - grants.len()) as u32;
        snapshot.ext.buddy_trust = (!grants.is_empty())
            .then(|| BoundedVec::new(grants))
            .transpose()
            .map_err(|_| AccountStateExportError::Snapshot)?;
    }
    if size(snapshot)? > limit {
        omitted += snapshot
            .ext
            .ignores
            .take()
            .map_or(0, |ignores| ignores.len() as u32);
    }
    Ok(omitted)
}

/// #181: friends' names within [`MAX_EXPORT_CONTACT_NAME_BYTES`], the most recently active
/// friends first; how many were left out.
fn contact_names(
    snapshot: &mut AccountStateExport,
    activity: &HashMap<hub_core::ids::AccountId, u64>,
) -> Result<u32, AccountStateExportError> {
    let Some(names) = snapshot.ext.contact_names.take() else {
        return Ok(0);
    };
    let mut names = names.into_inner();
    radix_order(&mut names, |name| {
        peer_priority(
            name.account_id,
            activity.get(&name.account_id).copied().unwrap_or(0),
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
    radix_order(&mut names, |name| *name.account_id.as_bytes());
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
    let mut required: HashSet<_> = snapshot.applied_checkpoint.into_iter().collect();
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
    let mut groups: HashMap<_, Vec<_>> = HashMap::new();
    for operation in operations {
        let body = &operation.unsigned.id_body;
        groups
            .entry((
                body.document_id,
                body.author_device_id,
                body.author_device_generation,
            ))
            .or_default()
            .push(operation);
    }
    let mut groups: Vec<_> = groups.into_values().collect();
    radix_order(&mut groups, |records| {
        // Preserve the old canonical document/device/generation tie order.
        let mut key = [0; 77];
        key[0] = u8::from(
            !records
                .iter()
                .any(|op| required.contains(&op.unsigned.operation_id)),
        );
        let latest = records
            .iter()
            .map(|op| op.unsigned.id_body.created_at_ms)
            .max()
            .unwrap_or(0);
        key[1..9].copy_from_slice(&(!latest).to_be_bytes());
        let body = &records[0].unsigned.id_body;
        key[9..41].copy_from_slice(body.document_id.as_bytes());
        key[41..73].copy_from_slice(body.author_device_id.as_bytes());
        key[73..].copy_from_slice(&body.author_device_generation.to_be_bytes());
        key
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
    radix_order(&mut kept, |op| *op.unsigned.operation_id.as_bytes());
    snapshot.omitted.account_records += (before - kept.len()) as u32;
    // Rule H (AP-5): the checkpoint is useless without every head operation it covers, so a
    // budget that drops any required group also drops the applied checkpoint.
    let kept_ids: HashSet<_> = kept.iter().map(|op| op.unsigned.operation_id).collect();
    if !required
        .iter()
        .all(|operation_id| kept_ids.contains(operation_id))
    {
        snapshot.applied_checkpoint = None;
    }
    let documents: HashSet<_> = kept
        .iter()
        .map(|op| op.unsigned.id_body.document_id)
        .collect();
    let mut origins = Vec::new();
    for body in std::mem::take(&mut snapshot.origin_descriptors).into_inner() {
        let id = hub_core::governance::derive_document_id(&body)
            .map_err(|_| AccountStateExportError::Incomplete)?;
        if documents.contains(&id) {
            origins.push(body);
        } else {
            snapshot.omitted.metadata += 1;
        }
    }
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
    #[test]
    fn export_003_fixed_width_order_visits_each_key_once_and_preserves_ties() {
        for n in [1024_usize, 2048] {
            let visits = std::cell::Cell::new(0);
            let mut rows: Vec<_> = (0..n).rev().collect();
            radix_order(&mut rows, |value| {
                visits.set(visits.get() + 1);
                (value % 8).to_be_bytes()
            });
            assert_eq!(visits.get(), n);
            assert!(
                rows.windows(2)
                    .all(|w| (w[0] % 8, w[1]) <= (w[1] % 8, w[0]))
            );
        }
    }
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

    fn statement(grantee: u32, sequence: u64, granted: bool) -> SignedBackupTrust {
        let mut bytes = [0; 32];
        bytes[..4].copy_from_slice(&grantee.to_be_bytes());
        bytes[31] = 1;
        SignedBackupTrust {
            version: WireVersion::new(),
            unsigned: hub_core::account_backup_buddy::BackupTrustUnsigned {
                version: WireVersion::new(),
                grantor: AccountId::from_bytes([0xee; 32]),
                grantee: AccountId::from_bytes(bytes),
                sequence,
                granted,
                ext: Default::default(),
            },
            root_signature: Ed25519Signature::from_bytes([3; 64]),
        }
    }

    /// BKP-03: past one list's worth of own statements every grant stays, then the newest
    /// revocations, and the list is sorted by friend; the export never fails on the count.
    #[test]
    fn own_statements_keep_every_grant_then_the_newest_revocations() {
        let max = hub_core::limits::MAX_RELATIONSHIP_PEERS;
        let mut statements: Vec<_> = (0..max as u32 + 200)
            .map(|index| statement(index, u64::from(index) + 1, false))
            .collect();
        statements.extend((0..3).map(|index| statement(900_000 + index, 1, true)));
        let kept = own_statements(statements);
        assert_eq!(kept.len(), max);
        assert_eq!(kept.iter().filter(|s| s.unsigned.granted).count(), 3);
        let oldest_kept = kept
            .iter()
            .filter(|s| !s.unsigned.granted)
            .map(|s| s.unsigned.sequence)
            .min()
            .unwrap();
        assert_eq!(oldest_kept, (max as u64 + 200) - (max as u64 - 3) + 1);
        assert!(
            kept.windows(2)
                .all(|pair| pair[0].unsigned.grantee < pair[1].unsigned.grantee)
        );
        assert!(BoundedVec::<_, { hub_core::limits::MAX_RELATIONSHIP_PEERS }>::new(kept).is_ok());
    }

    /// BKP-03: a copy still too large after every other step drops the buddy revocations, then
    /// the ignores' times, and keeps the grants.
    #[test]
    fn a_tight_copy_drops_revocations_then_ignores() {
        let mut snapshot = AccountStateExport {
            version: WireVersion::new(),
            owner: AccountId::from_bytes([0xee; 32]),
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
            account_carry: BoundedVec::new(Vec::new()).unwrap(),
            applied_checkpoint: None,
            omitted: Default::default(),
            origin_descriptors: BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        };
        snapshot.ext.buddy_trust = Some(
            BoundedVec::new(own_statements(
                (0..40)
                    .map(|index| statement(index, 1, index < 2))
                    .collect(),
            ))
            .unwrap(),
        );
        snapshot.ext.ignores = Some(
            BoundedVec::new(
                (0..40_u8)
                    .map(|byte| hub_core::account_state_export::ExportIgnore {
                        account_id: AccountId::from_bytes([byte; 32]),
                        ignored_at_ms: 1,
                    })
                    .collect(),
            )
            .unwrap(),
        );
        let full = size(&snapshot).unwrap();
        assert_eq!(
            policies(&mut snapshot, full).unwrap(),
            0,
            "a copy that fits keeps both"
        );
        assert_eq!(snapshot.ext.buddy_trust.as_ref().unwrap().len(), 40);

        assert_eq!(policies(&mut snapshot, full - 1).unwrap(), 38);
        let kept = snapshot.ext.buddy_trust.as_ref().unwrap();
        assert!(kept.len() == 2 && kept.as_slice().iter().all(|s| s.unsigned.granted));
        assert_eq!(
            snapshot.ext.ignores.as_ref().unwrap().len(),
            40,
            "revocations go first"
        );

        let tighter = size(&snapshot).unwrap() - 1;
        assert_eq!(policies(&mut snapshot, tighter).unwrap(), 40);
        assert!(snapshot.ext.ignores.is_none());
        assert_eq!(snapshot.ext.buddy_trust.as_ref().unwrap().len(), 2);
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
