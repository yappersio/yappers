//! Content fingerprints (ADR 0055 plan slice S46b): one digest per (topic,
//! account) pair of everything the lanes of that account in that channel
//! are judged against, as a [`GovernanceView`] reports it -- the account's
//! incarnations with effect, their denials, role and Admin grants and
//! sources of access with every loss that takes them, the losses of its
//! devices, each of those losses' statements in the channel with their lane
//! cutoffs and tips, whether the account is the owner and under which
//! incarnation, the default mask and the channel's type. Two governance
//! states with one fingerprint for a pair give every lane chain of it the
//! same profile, so a governance change re-judges only the lanes of the
//! pairs whose fingerprint changed.
//!
//! The encoding is canonical: every set is sorted before it is hashed, so a
//! view may yield it in any order.

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomOperationId},
    room_permission_controls::RoomPermissionOverrideTarget,
    room_permissions::RoomPermissions,
    room_scoped_operation::derive_room_scoped_content_fingerprint,
};

use super::{ScopedChainCutoffs, judge::GovernanceView};

/// A mask as content judging reads it: only the bits this build knows grant
/// (P-FORWARD-COMPAT D8). Version 3 uses a wide representation for bit16
/// and seven content needs; derived App index version3 rebuilds older rows.
fn mask_bytes(mask: RoomPermissions) -> [u8; 8] {
    (mask.bits() & RoomPermissions::ALL_ASSIGNABLE.bits()).to_be_bytes()
}

/// The fingerprint of `account_id`'s lanes in `channel_id` against `view`
/// (see the module documentation).
pub fn content_fingerprint<G: GovernanceView>(
    view: &G,
    channel_id: RoomChannelId,
    account_id: AccountId,
) -> [u8; 16] {
    let loss = |loss_id: RoomOperationId| {
        let mut entry = loss_id.as_bytes().to_vec();
        let statement = view.statement(loss_id, channel_id, account_id);
        push_statement(&mut entry, statement);
        entry
    };
    let owned = view.owner().filter(|(owner, _)| *owner == account_id);
    let mut inputs = b"room-content-permissions-v3\0".to_vec();
    inputs.push(u8::from(owned.is_some()));
    if let Some((_, membership)) = owned {
        inputs.extend(membership.as_bytes());
    }
    let everyone = view.everyone_permissions();
    inputs.extend(mask_bytes(everyone.standing));
    inputs.extend(mask_bytes(everyone.had));
    push_set(
        &mut inputs,
        everyone.losses.iter().map(|grant_loss| {
            let mut entry = loss(grant_loss.revocation_id);
            entry.extend(mask_bytes(grant_loss.bits));
            entry.push(u8::from(grant_loss.reduction));
            entry
        }),
    );
    let mut targets = std::collections::BTreeSet::new();
    targets.insert(RoomPermissionOverrideTarget::Everyone);
    for membership in view.account_incarnations(account_id) {
        targets.extend(
            view.incarnation_grants(account_id, membership)
                .filter_map(|grant| grant.role_id)
                .map(|role_id| RoomPermissionOverrideTarget::Role { role_id }),
        );
    }
    push_set(
        &mut inputs,
        targets.into_iter().filter_map(|target| {
            let layer = view.channel_permission_override(channel_id, target)?;
            let mut entry = Vec::new();
            match target {
                RoomPermissionOverrideTarget::Everyone => entry.push(0),
                RoomPermissionOverrideTarget::Role { role_id } => {
                    entry.push(1);
                    entry.extend(role_id.as_bytes());
                }
                RoomPermissionOverrideTarget::Unknown { .. } => return None,
            }
            entry.push(u8::from(layer.active));
            entry.extend(mask_bytes(layer.allow));
            entry.extend(mask_bytes(layer.deny));
            entry.extend(mask_bytes(layer.had_allow));
            push_set(
                &mut entry,
                layer.losses.iter().map(|override_loss| {
                    let mut entry = loss(override_loss.revocation_id);
                    entry.extend(mask_bytes(override_loss.dropped_allow));
                    entry.extend(mask_bytes(override_loss.added_deny));
                    entry
                }),
            );
            Some(entry)
        }),
    );
    let channel_kind = view.channel_kind(channel_id).map_or(0, |kind| kind.code());
    inputs.extend(channel_kind.to_be_bytes());
    let incarnations = view.account_incarnations(account_id).map(|membership| {
        let mut entry = membership.as_bytes().to_vec();
        let ineffective = view.ineffective_access_grant(channel_id, account_id, membership);
        entry.push(u8::from(ineffective));
        let denials = view.incarnation_denials(account_id, membership);
        push_set(&mut entry, denials.map(loss));
        let grants = view
            .incarnation_grants(account_id, membership)
            .map(|grant| {
                let mut entry = Vec::new();
                push_id(&mut entry, grant.role_id);
                entry.extend(mask_bytes(grant.standing));
                entry.extend(mask_bytes(grant.had));
                let losses = grant.losses.iter().map(|grant_loss| {
                    let mut entry = loss(grant_loss.revocation_id);
                    entry.extend(mask_bytes(grant_loss.bits));
                    entry.push(u8::from(grant_loss.reduction));
                    entry
                });
                push_set(&mut entry, losses);
                entry
            });
        push_set(&mut entry, grants);
        let sources = view
            .access_sources(channel_id, account_id, membership)
            .into_iter()
            .map(|source| {
                let mut entry = vec![source.level as u8];
                push_set(&mut entry, source.losses.into_iter().map(loss));
                entry
            });
        push_set(&mut entry, sources);
        entry
    });
    push_set(&mut inputs, incarnations);
    let devices = view
        .account_device_losses(account_id)
        .map(|(loss_id, device_id, generation)| {
            let mut entry = loss(loss_id);
            entry.extend(device_id.as_bytes());
            entry.extend(generation.to_be_bytes());
            entry
        });
    push_set(&mut inputs, devices);
    derive_room_scoped_content_fingerprint(&inputs)
}

/// Appends `entries` as a set: their count, then each length-prefixed in
/// ascending byte order.
fn push_set(out: &mut Vec<u8>, entries: impl Iterator<Item = Vec<u8>>) {
    let mut entries: Vec<Vec<u8>> = entries.collect();
    entries.sort_unstable();
    push_len(out, entries.len());
    for entry in entries {
        push_len(out, entry.len());
        out.extend(entry);
    }
}

fn push_len(out: &mut Vec<u8>, len: usize) {
    out.extend((len as u64).to_be_bytes());
}

fn push_id(out: &mut Vec<u8>, id: Option<RoomOperationId>) {
    match id {
        Some(id) => {
            out.push(1);
            out.extend(id.as_bytes());
        }
        None => out.push(0),
    }
}

/// Appends a loss's statement: absent, or every chain it lists with every
/// tip stated for it.
fn push_statement(out: &mut Vec<u8>, statement: Option<&ScopedChainCutoffs>) {
    let Some(statement) = statement else {
        out.push(0);
        return;
    };
    out.push(1);
    for ((membership, device_id, generation), tips) in statement.chains() {
        push_id(out, *membership);
        out.extend(device_id.as_bytes());
        out.extend(generation.to_be_bytes());
        push_len(out, tips.len());
        for (author_seq, tip) in tips {
            out.extend(author_seq.to_be_bytes());
            out.extend(tip.as_bytes());
        }
    }
}
