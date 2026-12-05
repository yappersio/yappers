//! Shared roots are sealed once; channel epoch keys and historical grants stay scoped.
use super::{ScopedRoomError, ScopedRoomUseCases, authoring, epoch_rotation, governance, index};
use hub_core::{
    audience_key::{
        AudienceChannelBinding, AudienceRootContext, AudienceRootEpochIdBody,
        derive_audience_root_epoch_id,
    },
    channel_epoch_key_grant::CompactKeyGrantAad,
    channel_key_epoch::{ChannelKeyEpochIdBody, derive_channel_key_epoch_id},
    ids::RoomOperationId,
    room_scoped_control::ChannelKeyHistory,
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_writer::{decode_room_scoped_writer_keys_sealed, keys_sealed_grantor},
    wire::{WireVersion, derive_encryption_key_id},
};
use hub_crypto::{
    DeviceKeyBundle, OsEntropy,
    audience_key::{
        AudienceHistoryRootKey, AudienceRootKey, open_audience_root_grant, seal_audience_root_grant,
    },
};
use hub_room::{AcceptedRoomAccountAuthority, GovernanceState, ScopedChannelKeyEpoch};
use std::sync::Arc;

pub(super) type AudienceRoots = (Arc<AudienceRootKey>, Option<Arc<AudienceHistoryRootKey>>);

/// How long an older Space root's own key part stays after a newer root
/// covers it (holders review finding 6), counted from the covering root's
/// creation: long enough for any reader still catching up on the newer root
/// to open it.
pub(super) const ROOT_PART_GRACE_MS: u64 = 72 * 60 * 60 * 1_000;

/// Holders review finding 6: deletes this device's own key parts of the
/// Space-line roots `newest` covers through its history chain, once the root
/// covering each is older than [`ROOT_PART_GRACE_MS`]. A root is covered when
/// this device holds `newest`'s history key and every link from `newest` down
/// to it opens (SD-11: really opened, not merely present) to the older root's
/// key and history key, both matching their commitments, so
/// [`ScopedRoomUseCases::open_audience_roots`] still opens it and everything
/// below it by walking the chain. A link sealed without the previous history
/// key (a rotator whose own grant carried none) ends the walk: the older
/// root's own part holds the only key further down. The walk stops at the
/// first root whose part is gone -- everything older went with an earlier
/// walk -- so each part is read and deleted once over the Space's life.
pub(super) fn prune_covered_root_parts(
    app: &crate::HubApp,
    state: &GovernanceState,
    newest: &ScopedChannelKeyEpoch,
    now_ms: u64,
) -> Result<usize, ScopedRoomError> {
    let line = state.space_line();
    let Some(newest_root) = newest.audience_root.as_ref() else {
        return Ok(0);
    };
    if newest.epoch_id_body.channel_id != line {
        return Ok(0);
    }
    let mut history = app
        .scoped_room_runtime
        .cached_audience_roots(newest_root.root_id)
        .and_then(|(_, history)| history);
    let roots: std::collections::BTreeMap<[u8; 32], &AudienceRootContext> = state
        .channel_key_epochs(line)
        .filter_map(|candidate| {
            let root: &AudienceRootContext = candidate.audience_root.as_deref()?;
            Some((root.root_id, root))
        })
        .collect();
    let links: std::collections::BTreeMap<[u8; 32], RootLink> = state
        .channel_key_epochs(line)
        .filter_map(|candidate| {
            let root = candidate.audience_root.as_ref()?;
            Some((
                root.root_id,
                RootLink {
                    epoch_id: candidate.epoch_id,
                    previous_root_id: root.previous_root_id,
                    created_at_ms: state.created_at(candidate.operation_id),
                },
            ))
        })
        .collect();
    // Opens `current`'s link under the history key reached so far; covered only when it
    // yields the previous root's key and history key, both matching their commitments.
    let opens_previous_history = |current: [u8; 32]| -> bool {
        let (Some(root), Some(held)) = (roots.get(&current), history.as_deref()) else {
            return false;
        };
        let Some(previous) = root.previous_root_id.and_then(|id| roots.get(&id)) else {
            return false;
        };
        let Ok((key, Some(next))) =
            hub_crypto::audience_key::open_audience_history_link(root, held)
        else {
            return false;
        };
        if key.commitment(&previous.root_id) != previous.key_commitment
            || next.commitment(&previous.root_id) != previous.history_commitment
        {
            return false;
        }
        history = Some(Arc::new(next));
        true
    };
    let store = app.store();
    let mut failed = None;
    let covered = covered_root_parts(
        &links,
        newest_root.root_id,
        now_ms,
        |epoch_id| match store.room_scoped_key_part(state.room_id(), line, epoch_id) {
            Ok(part) => part.is_some(),
            Err(error) => {
                failed = Some(error);
                false
            }
        },
        opens_previous_history,
    );
    if let Some(error) = failed {
        return Err(error.into());
    }
    for epoch_id in &covered {
        store.delete_room_scoped_key_part(state.room_id(), line, *epoch_id)?;
    }
    Ok(covered.len())
}

/// One Space-line root as [`covered_root_parts`] walks it.
#[derive(Clone, Copy, Debug)]
pub(super) struct RootLink {
    pub(super) epoch_id: hub_core::ids::ChannelKeyEpochId,
    pub(super) previous_root_id: Option<[u8; 32]>,
    pub(super) created_at_ms: Option<u64>,
}

/// The epochs whose own parts [`prune_covered_root_parts`] deletes: walking
/// from the root `newest` back, every older root with a part (`has_part`)
/// whose covering root is older than [`ROOT_PART_GRACE_MS`], while
/// `opens_previous_history(current)` says `current`'s link opened to the older
/// root's key and history key (asked in walk order, so it can carry the
/// history key it reached). A link that does not, or the first older root
/// whose part is already gone, ends the walk, so `has_part` is asked once per
/// part over the Space's life.
pub(super) fn covered_root_parts(
    links: &std::collections::BTreeMap<[u8; 32], RootLink>,
    newest: [u8; 32],
    now_ms: u64,
    mut has_part: impl FnMut(hub_core::ids::ChannelKeyEpochId) -> bool,
    mut opens_previous_history: impl FnMut([u8; 32]) -> bool,
) -> Vec<hub_core::ids::ChannelKeyEpochId> {
    let mut covered = Vec::new();
    let mut current = newest;
    while let Some(link) = links.get(&current) {
        let Some(previous_id) = link.previous_root_id else {
            break;
        };
        let Some(previous) = links.get(&previous_id) else {
            break;
        };
        if !has_part(previous.epoch_id) || !opens_previous_history(current) {
            break;
        }
        // SD-11: the grace runs from the moment the newer root covered the older one.
        if link
            .created_at_ms
            .is_some_and(|created| now_ms.saturating_sub(created) > ROOT_PART_GRACE_MS)
        {
            covered.push(previous.epoch_id);
        }
        current = previous_id;
    }
    covered
}

pub(super) struct AudienceEpoch {
    pub binding: AudienceChannelBinding,
    pub root: AudienceRootContext,
    pub key: Arc<AudienceRootKey>,
    pub history: Option<Arc<AudienceHistoryRootKey>>,
    pub operations: Vec<SignedRoomScopedOperation>,
}
impl AudienceEpoch {
    pub fn channel_history(
        &self,
        channel: &ChannelKeyEpochIdBody,
    ) -> Result<Option<ChannelKeyHistory>, ScopedRoomError> {
        self.history
            .as_ref()
            .map(|history| {
                let key = history.channel_key(&self.root, channel)?;
                Ok(ChannelKeyHistory {
                    key_commitment: hub_crypto::derive_channel_history_key_commitment(
                        derive_channel_key_epoch_id(channel)?,
                        &key,
                    ),
                    link: None,
                })
            })
            .transpose()
    }
}
impl ScopedRoomUseCases {
    /// Opens a retired root with the history links of the root chain that
    /// succeeded it: the direct grant first, then a backward walk from the
    /// newest root this device can open, following `previous_root_id`.
    pub(super) fn open_audience_roots(
        &self,
        device: &DeviceKeyBundle,
        state: &GovernanceState,
        epoch: &ScopedChannelKeyEpoch,
        pending: &[SignedRoomScopedOperation],
    ) -> Result<Option<AudienceRoots>, ScopedRoomError> {
        if let Some(keys) = self.open_audience_roots_direct(device, state, epoch, pending)? {
            return Ok(Some(keys));
        }
        let Some(target) = epoch.audience_root.as_ref() else {
            return Ok(None);
        };
        let target_root_id = target.root_id;
        let line = state.space_line();
        // One map for the whole walk: every root to the Space-line epoch that
        // announced it.
        let roots: std::collections::BTreeMap<[u8; 32], &ScopedChannelKeyEpoch> = state
            .channel_key_epochs(line)
            .filter_map(|candidate| {
                let root = candidate.audience_root.as_ref()?;
                Some((root.root_id, candidate))
            })
            .collect();
        #[cfg(test)]
        note_audience_root_chain_scan();
        // Start at the newest root this device can open: the current one by
        // its grant, else the newest one it had already opened this run.
        let newest = state
            .channel_key_epoch(line)
            .filter(|candidate| candidate.audience_root.is_some());
        let start = match newest {
            Some(newest) => self
                .open_audience_roots_direct(device, state, newest, pending)?
                .map(|keys| (newest, keys)),
            None => None,
        };
        let start = match start {
            Some(start) => start,
            None => {
                let cached = roots
                    .values()
                    .filter_map(|candidate| {
                        let root = candidate.audience_root.as_ref()?;
                        let keys = self
                            .app
                            .scoped_room_runtime
                            .cached_audience_roots(root.root_id)?;
                        Some((*candidate, keys))
                    })
                    .max_by_key(|(candidate, _)| candidate.epoch);
                let Some(start) = cached else {
                    return Ok(None);
                };
                start
            }
        };
        let (mut current, mut held) = start;
        loop {
            let current_root = current.audience_root.as_ref().unwrap();
            if current_root.root_id == target_root_id {
                return Ok(Some(held));
            }
            let Some(previous_root_id) = current_root.previous_root_id else {
                return Ok(None);
            };
            let Some(previous) = roots.get(&previous_root_id) else {
                return Ok(None);
            };
            let previous_root = previous.audience_root.as_ref().unwrap();
            let Some(history) = held.1.as_deref() else {
                return Ok(None);
            };
            let Ok((key, history)) =
                hub_crypto::audience_key::open_audience_history_link(current_root, history)
            else {
                return Ok(None);
            };
            if key.commitment(&previous_root.root_id) != previous_root.key_commitment
                || history.as_ref().is_some_and(|history| {
                    history.commitment(&previous_root.root_id) != previous_root.history_commitment
                })
            {
                return Ok(None);
            }
            held = self
                .app
                .scoped_room_runtime
                .cache_audience_roots(previous_root.root_id, (key, history));
            current = *previous;
        }
    }

    fn open_audience_roots_direct(
        &self,
        device: &DeviceKeyBundle,
        state: &GovernanceState,
        epoch: &ScopedChannelKeyEpoch,
        pending: &[SignedRoomScopedOperation],
    ) -> Result<Option<AudienceRoots>, ScopedRoomError> {
        let (Some(binding), Some(root)) = (epoch.audience, epoch.audience_root.as_ref()) else {
            return Ok(None);
        };
        if let Some(keys) = self
            .app
            .scoped_room_runtime
            .cached_audience_roots(binding.root_id)
        {
            return Ok(Some(keys));
        }
        // The uncommitted batch is locally signed and already judged by governance::sign.
        for operation in pending {
            let Ok(action) = decode_room_scoped_writer_keys_sealed(operation) else {
                continue;
            };
            if action.epoch_id != binding.epoch || action.ext.audience_root != Some(binding.root_id)
            {
                continue;
            }
            for group in action.groups.as_slice() {
                if let Some(grant) = group.device(device.device_id()) {
                    let aad = group.aad(
                        binding.epoch,
                        &keys_sealed_grantor(operation),
                        grant,
                        device.encryption_key().key_id(),
                    );
                    if let Ok(keys) = open_audience_root_grant(device, &aad, root, grant) {
                        return Ok(Some(
                            self.app
                                .scoped_room_runtime
                                .cache_audience_roots(binding.root_id, keys),
                        ));
                    }
                }
            }
        }
        for counted in index::counted_key_grants(
            self.app.store(),
            state,
            binding.epoch,
            Some(device.device_id()),
        )? {
            let grant = &counted.grant;
            if grant.audience_root != Some(binding.root_id) {
                continue;
            }
            let aad = grant.group.aad(
                binding.epoch,
                &grant.grantor,
                &grant.device,
                device.encryption_key().key_id(),
            );
            if let Ok(keys) = open_audience_root_grant(device, &aad, root, &grant.device) {
                return Ok(Some(
                    self.app
                        .scoped_room_runtime
                        .cache_audience_roots(binding.root_id, keys),
                ));
            }
        }
        if let Some(carrier) = state.channel_key_epoch_by_id(binding.channel, binding.epoch)
            && let Some(part) = self.app.store().room_scoped_key_part(
                state.room_id(),
                binding.channel,
                binding.epoch,
            )?
            && super::key_bundle::open_part(&self.app, device, state, carrier, &part)?.is_some()
            && let Some(grant) = part.group.device(device.device_id())
        {
            let aad = part.group.aad(
                binding.epoch,
                &part.grantor,
                grant,
                device.encryption_key().key_id(),
            );
            if let Ok(keys) = open_audience_root_grant(device, &aad, root, grant) {
                return Ok(Some(
                    self.app
                        .scoped_room_runtime
                        .cache_audience_roots(binding.root_id, keys),
                ));
            }
        }
        Ok(None)
    }

    /// Current-root delivery only: never grants a retired root for historical repair.
    #[expect(
        clippy::too_many_arguments,
        reason = "Audience grants bind the current device and authority to channel recipients and the pending operation batch."
    )]
    pub(super) fn author_audience_grants(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        state: &GovernanceState,
        channel: hub_core::ids::RoomChannelId,
        recipients: &[(hub_core::ids::AccountId, RoomOperationId)],
        pending: &[SignedRoomScopedOperation],
        now_ms: u64,
    ) -> Result<
        Option<(
            hub_core::ids::ChannelKeyEpochId,
            Vec<SignedRoomScopedOperation>,
        )>,
        ScopedRoomError,
    > {
        if state.is_archived() || state.channel_line(channel) != Some(state.space_line()) {
            return Ok(None);
        }
        let Some(epoch) = state.channel_key_epoch(state.space_line()) else {
            return Ok(None);
        };
        // An epoch whose root announcement is unknown here grants nothing.
        let (Some(binding), Some(root)) = (epoch.audience, epoch.audience_root.as_ref()) else {
            return Ok(None);
        };
        if !state.audience_grantable(binding.root_id, binding.audience_id) {
            return Ok(None);
        }
        let Some((key, history)) = self.open_audience_roots(device, state, epoch, pending)? else {
            return Ok(None);
        };
        let material = AudienceEpoch {
            binding,
            root: (**root).clone(),
            key,
            history,
            operations: Vec::new(),
        };
        let held = index::counted_key_holders(self.app.store(), state, epoch.epoch_id)?;
        let space_channels = space_line_channels(state);
        let mut grants = Vec::new();
        for (account, membership) in recipients {
            if state.membership(*account) != Some(*membership) {
                continue;
            }
            let recipient = match self.resolve_authority(state.room_id(), *account) {
                Ok(recipient) => recipient,
                Err(ScopedRoomError::AuthorityUnavailable { .. }) => continue,
                Err(error) => return Err(error),
            };
            // At most the recipient's served devices; never enumerate other members on join.
            for grant in seal_root_to_account(
                device,
                author,
                state,
                &material,
                &recipient,
                *membership,
                &space_channels,
            )? {
                let target = &grant.entry.device;
                if !held.contains(&(*account, target.device_id, target.device_generation)) {
                    grants.push(grant);
                }
            }
        }
        let operations = authoring::author_keys_sealed_operations_with_root(
            &self.app,
            device,
            author,
            state,
            channel,
            pending,
            grants,
            now_ms,
            Some(binding.root_id),
        )?;
        Ok(Some((epoch.epoch_id, operations)))
    }

    fn audience_unexposed(
        &self,
        state: &GovernanceState,
        epoch: &ScopedChannelKeyEpoch,
    ) -> Result<bool, ScopedRoomError> {
        // A root published as a bundle names its holders only in the bundle,
        // never in seal rows: judge it as the rotation does
        // (`epoch_rotation::epoch_refresh_with_bundles`). A standing this
        // device cannot decide counts as exposed: a fresh root costs one
        // rotation, a reused exposed one would key every later channel for
        // whoever lost access.
        match super::key_bundle::epoch_sealing(&self.app, state, epoch) {
            Ok(super::key_bundle::EpochSealing::Inline) => {}
            Ok(super::key_bundle::EpochSealing::Bundle) => {
                if !self.bundle_root_unexposed(state, epoch)? {
                    return Ok(false);
                }
            }
            Err(ScopedRoomError::Pending { .. }) => return Ok(false),
            Err(error) => return Err(error),
        }
        let mut authorities = std::collections::BTreeMap::new();
        for (account, device, generation) in
            index::counted_key_holders(self.app.store(), state, epoch.epoch_id)?
        {
            if state.membership(account).is_none() {
                if state.left_open_space_by_choice(account) {
                    continue;
                }
                return Ok(false);
            }
            if let std::collections::btree_map::Entry::Vacant(e) = authorities.entry(account) {
                match self.resolve_authority(state.room_id(), account) {
                    Ok(authority) => {
                        e.insert(epoch_rotation::AccountDevices::of(&authority));
                    }
                    Err(ScopedRoomError::AuthorityUnavailable { .. }) => continue,
                    Err(error) => return Err(error),
                }
            }
            if authorities
                .get(&account)
                .is_some_and(|devices| devices.inactive.contains(&(device, generation)))
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether `epoch`, a Space root published as a bundle, reached no one
    /// who lost access since: no signed loss took a holder's standing and no
    /// revoked device held its part.
    fn bundle_root_unexposed(
        &self,
        state: &GovernanceState,
        epoch: &ScopedChannelKeyEpoch,
    ) -> Result<bool, ScopedRoomError> {
        let Some(standing) =
            governance::bundle_epoch_standing(&self.app, state.room_id(), epoch.epoch_id)?
        else {
            return Ok(false);
        };
        if standing.exposed {
            return Ok(false);
        }
        match super::key_bundle::current_device_exposure(
            &self.app,
            state,
            epoch.epoch_id_body.channel_id,
        ) {
            Ok(None) => Ok(true),
            Ok(Some(_)) | Err(ScopedRoomError::Pending { .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Called only by the existing epoch-authoring paths, never by join.
    /// `link_history` is false for the retirement a policy split authors: the
    /// new root then carries no link to the root the split retires.
    pub(super) fn prepare_audience_epoch(
        &self,
        device: &DeviceKeyBundle,
        state: &GovernanceState,
        channel: &ChannelKeyEpochIdBody,
        pending: &[SignedRoomScopedOperation],
        link_history: bool,
        now_ms: u64,
    ) -> Result<Option<AudienceEpoch>, ScopedRoomError> {
        let Some(sealed) =
            self.seal_audience_epoch(device, state, channel, pending, link_history)?
        else {
            return Ok(None);
        };
        self.finish_audience_epoch(device, state, sealed, pending, now_ms)
            .map(Some)
    }

    /// [`Self::prepare_audience_epoch`]'s part that needs no room lock: the
    /// new root, or the current one when it can be reused, and a new root
    /// sealed to every member's served devices, assembled as a bundle above
    /// a small one. It reads `state` and the store and writes nothing but
    /// the key caches, so a rotation runs it against a governance snapshot
    /// with no lock held and commits with
    /// [`Self::finish_audience_epoch`] only while that snapshot is still the
    /// room's governance.
    pub(super) fn seal_audience_epoch(
        &self,
        device: &DeviceKeyBundle,
        state: &GovernanceState,
        channel: &ChannelKeyEpochIdBody,
        pending: &[SignedRoomScopedOperation],
        link_history: bool,
    ) -> Result<Option<SealedAudienceEpoch>, ScopedRoomError> {
        let Some(audience_id) = state.channel_audience(channel.channel_id) else {
            return Ok(None);
        };
        let line = state.space_line();
        let previous = state.channel_key_epoch(line);
        let previous_root = previous.and_then(|e| e.audience).map(|b| b.root_id);
        let replacing = state
            .channel_key_epoch(channel.channel_id)
            .and_then(|e| e.audience)
            .map(|b| b.root_id);
        if let Some(carrier) = previous
            && carrier
                .audience
                .is_some_and(|b| Some(b.root_id) != replacing)
            && state.audience_active(carrier.audience.unwrap().root_id, audience_id)
            && self.audience_unexposed(state, carrier)?
            && let Some((key, history)) =
                self.open_audience_roots(device, state, carrier, pending)?
        {
            let mut binding = carrier.audience.unwrap();
            binding.operation = Some(carrier.operation_id);
            binding.policy_stamp = state.channel_policy_stamp(channel.channel_id);
            return Ok(Some(SealedAudienceEpoch::Reused(Box::new(AudienceEpoch {
                binding,
                root: (**carrier.audience_root.as_ref().unwrap()).clone(),
                key,
                history,
                operations: Vec::new(),
            }))));
        }
        let mut entropy = OsEntropy;
        let key = AudienceRootKey::generate(&mut entropy)?;
        let history = AudienceHistoryRootKey::generate(&mut entropy)?;
        let mut root_channel = ChannelKeyEpochIdBody {
            channel_id: line,
            epoch: previous.map_or(1, |e| e.epoch.saturating_add(1)),
            previous_epoch_id: previous.map(|e| e.epoch_id),
            // A placeholder until the derived key is known; key derivation
            // ignores the commitment.
            key_commitment: [1; 32],
            ..*channel
        };
        let root_epoch = AudienceRootEpochIdBody {
            version: WireVersion::new(),
            room_id: channel.room_id,
            audience_id,
            epoch: previous
                .and_then(|e| e.audience_root.as_ref())
                .map_or(1, |r| r.epoch.epoch.saturating_add(1)),
            issuer_account_id: channel.issuer_account_id,
            issuer_device_id: channel.issuer_device_id,
            issuer_device_generation: channel.issuer_device_generation,
            // The carrier's own nonce, not its id: the id now commits to the
            // key and cannot be an input to it.
            nonce: root_channel.nonce,
        };
        let root_id = derive_audience_root_epoch_id(&root_epoch)?;
        let mut root = AudienceRootContext {
            epoch: root_epoch,
            root_id,
            key_commitment: key.commitment(&root_id),
            history_commitment: history.commitment(&root_id),
            anchor: authoring::current_anchor_after(
                self.app.store(),
                state,
                channel.room_id,
                None,
                pending,
            )?,
            previous_root_id: previous_root,
            ext: hub_core::audience_key::AudienceRootContextExtensions::default(),
        };
        if link_history
            && let Some(previous) = previous
            && previous.audience_root.is_some()
            && let Some(previous_binding) = previous.audience
            && state.audience_grantable(previous_binding.root_id, audience_id)
            && let Some((previous_key, previous_history)) =
                self.open_audience_roots(device, state, previous, pending)?
        {
            root.ext.history_link = Some(hub_crypto::audience_key::seal_audience_history_link(
                &root,
                &history,
                &previous_key,
                previous_history.as_deref(),
                &mut entropy,
            )?);
        }
        let epoch_key = key.channel_key(&root, &root_channel)?;
        root_channel.key_commitment = hub_crypto::derive_channel_epoch_key_commitment(&epoch_key);
        let carrier_id = derive_channel_key_epoch_id(&root_channel)?;
        let binding = AudienceChannelBinding {
            root_id,
            audience_id,
            policy_stamp: [0; 32],
            channel: line,
            epoch: carrier_id,
            operation: None,
        };
        let (key, history) = self
            .app
            .scoped_room_runtime
            .cache_audience_roots(root_id, (key, Some(history)));
        let material = AudienceEpoch {
            binding,
            root,
            key,
            history,
            operations: Vec::new(),
        };
        let mut action = hub_core::room_scoped_control::ChannelKeyEpochAnnouncementAction {
            version: WireVersion::new(),
            epoch: root_channel,
            reason: if previous.is_some() {
                hub_core::room_scoped_control::ChannelKeyEpochReasonKind::MEMBERSHIP_CHANGED
            } else {
                hub_core::room_scoped_control::ChannelKeyEpochReasonKind::INITIAL
            },
            ext: Default::default(),
        };
        action.ext.audience = Some(binding);
        action.ext.audience_root = Some(material.root.clone());
        let author = self.local_account_authority(state.room_id())?;
        let space_channels = space_line_channels(state);
        let mut grants = Vec::new();
        let mut skipped = Vec::new();
        for (account, membership) in state.members() {
            let recipient = match self.resolve_authority(state.room_id(), account) {
                Ok(recipient) => recipient,
                Err(ScopedRoomError::AuthorityUnavailable { .. }) => {
                    skipped.push(account);
                    continue;
                }
                Err(error) => return Err(error),
            };
            grants.extend(seal_root_to_account(
                device,
                &author,
                state,
                &material,
                &recipient,
                membership,
                &space_channels,
            )?);
        }
        // The Space root seals to every member. Above a small bundle, publish
        // them as one root bundle so each reader stores only its own part.
        let bundle = if super::key_bundle::BUNDLE_ROTATIONS_ENABLED && grants.len() > 64 {
            Some(
                hub_core::key_bundle::KeyBundle::assemble(
                    hub_core::key_bundle::KeyBundleIdentity {
                        room_id: state.room_id(),
                        line_id: line,
                        epoch_id: material.binding.epoch,
                        sealer: hub_core::channel_epoch_key_grant::KeyGrantor {
                            account_id: author.account_id(),
                            device_id: device.device_id(),
                            device_generation: device.generation(),
                            manifest_id: author.current_manifest().manifest_id,
                        },
                    },
                    grants.iter().map(|grant| grant.entry.clone()).collect(),
                )
                .map_err(|_| {
                    ScopedRoomError::Rejected(hub_room::ScopedRejectReason::InvalidPayload)
                })?,
            )
        } else {
            None
        };
        if let Some(bundle) = &bundle {
            action.ext.key_bundle = Some(bundle.commitment().map_err(|_| {
                ScopedRoomError::Rejected(hub_room::ScopedRejectReason::InvalidPayload)
            })?);
        }
        // The bundle's bulk, its parts, is written here, unlisted; the locked
        // part lists it (`finish_audience_epoch`).
        let staged = match &bundle {
            Some(bundle) => self.app.store().stage_room_scoped_key_bundle_parts(
                bundle,
                super::key_bundle_holders::held_bundle_budget(state, line),
            )?,
            None => false,
        };
        Ok(Some(SealedAudienceEpoch::Fresh(Box::new(
            FreshAudienceEpoch {
                material,
                action,
                line,
                channel_id: channel.channel_id,
                grants,
                skipped,
                bundle,
                staged,
            },
        ))))
    }

    /// [`Self::prepare_audience_epoch`]'s part under the room lock: what
    /// [`Self::seal_audience_epoch`] sealed, its owed readers noted, its root
    /// announcement signed after `pending`, and its staged bundle held for
    /// the commit that carries the announcement
    /// (`governance::hold_bundle_listing`) or its seals authored. Cheap: one
    /// signature per operation.
    pub(super) fn finish_audience_epoch(
        &self,
        device: &DeviceKeyBundle,
        state: &GovernanceState,
        sealed: SealedAudienceEpoch,
        pending: &[SignedRoomScopedOperation],
        now_ms: u64,
    ) -> Result<AudienceEpoch, ScopedRoomError> {
        let fresh = match sealed {
            SealedAudienceEpoch::Reused(material) => return Ok(*material),
            SealedAudienceEpoch::Fresh(fresh) => *fresh,
        };
        let FreshAudienceEpoch {
            mut material,
            action,
            line,
            channel_id,
            grants,
            skipped,
            bundle,
            staged,
        } = fresh;
        let author = self.local_account_authority(state.room_id())?;
        if bundle.is_some() {
            // Review R5: a member skipped for want of its authority stays
            // owed the root, never silently a holder.
            epoch_rotation::locked_phase("note_skipped", || {
                epoch_rotation::note_skipped(self.app.store(), material.binding.epoch, &skipped)
            })?;
        }
        let control =
            hub_core::room_scoped_control::RoomScopedControlAction::channel_key_epoch(&action)?
                .anchored(material.root.anchor.clone());
        let announcement = epoch_rotation::locked_phase("sign_root", || {
            governance::sign(
                &self.app,
                device,
                authoring::space_scope(state.room_id()),
                &author,
                &control,
                pending,
                now_ms,
            )
        })?;
        if let Some(bundle) = &bundle {
            if staged {
                governance::hold_bundle_listing(
                    &self.app,
                    state.room_id(),
                    announcement.unsigned.operation_id,
                    hub_store::KeyBundleListing::of(
                        state.room_id(),
                        line,
                        bundle,
                        u64::from(material.root.epoch.epoch),
                        super::key_bundle_holders::held_bundle_budget(state, line),
                    ),
                )?;
            }
            let own = epoch_rotation::locked_phase("own_part_find", || {
                bundle.header.chunk_for(device.device_id())
            });
            if let Some(index) = own {
                let chunk = hub_core::codec::decode_canonical_body::<
                    hub_core::key_bundle::KeyBundleChunk,
                >(&bundle.chunks[index])?;
                if let Some(part) = super::key_bundle::own_part(
                    &bundle.header,
                    &chunk,
                    index,
                    &bundle.chunks[index],
                    device.device_id(),
                ) {
                    self.app.store().put_room_scoped_key_part(
                        state.room_id(),
                        line,
                        material.binding.epoch,
                        &part,
                    )?;
                }
            }
            material.operations.push(announcement.clone());
        } else {
            let mut batch = pending.to_vec();
            batch.push(announcement.clone());
            let sealed = authoring::author_keys_sealed_operations_with_root(
                &self.app,
                device,
                &author,
                state,
                channel_id,
                &batch,
                grants,
                now_ms,
                Some(material.root.root_id),
            )?;
            material.operations.push(announcement.clone());
            material.operations.extend(sealed);
        }
        material.binding.operation = Some(announcement.unsigned.operation_id);
        material.binding.policy_stamp = state.channel_policy_stamp(channel_id);
        Ok(material)
    }
}

/// What [`ScopedRoomUseCases::seal_audience_epoch`] prepares without the
/// room lock.
pub(super) enum SealedAudienceEpoch {
    /// The current root, still unexposed: nothing to seal or announce.
    Reused(Box<AudienceEpoch>),
    /// A new root, sealed to every member it could resolve.
    Fresh(Box<FreshAudienceEpoch>),
}

impl SealedAudienceEpoch {
    /// The hash of the bundle whose parts the sealing staged, if any: what a
    /// rotation that does not commit deletes.
    pub(super) fn staged_bundle(&self) -> Option<[u8; 32]> {
        match self {
            Self::Reused(_) => None,
            Self::Fresh(fresh) => fresh
                .bundle
                .as_ref()
                .filter(|_| fresh.staged)
                .map(|bundle| hub_core::key_bundle::derive_key_bundle_hash(&bundle.header_bytes)),
        }
    }

    /// The root's material: its binding, context and keys.
    pub(super) fn material(&self) -> &AudienceEpoch {
        match self {
            Self::Reused(material) => material.as_ref(),
            Self::Fresh(fresh) => &fresh.material,
        }
    }
}

/// A new audience root, sealed and not yet announced.
pub(super) struct FreshAudienceEpoch {
    material: AudienceEpoch,
    action: hub_core::room_scoped_control::ChannelKeyEpochAnnouncementAction,
    line: hub_core::ids::RoomChannelId,
    channel_id: hub_core::ids::RoomChannelId,
    grants: Vec<authoring::SealedEpochKey>,
    skipped: Vec<hub_core::ids::AccountId>,
    bundle: Option<hub_core::key_bundle::KeyBundle>,
    /// Its bundle's parts are written, unlisted.
    staged: bool,
}

/// The channels on the Space's key line: the public ones, whose whole
/// history a reader must hold for the root's history key to be sealed to
/// it. Read once per rotation, never once per member.
pub(super) fn space_line_channels(state: &GovernanceState) -> Vec<hub_core::ids::RoomChannelId> {
    state
        .channels()
        .filter(|(id, _)| state.channel_line(*id) == Some(state.space_line()))
        .map(|(id, _)| id)
        .collect()
}

pub(super) fn seal_root_to_account(
    device: &DeviceKeyBundle,
    author: &AcceptedRoomAccountAuthority,
    state: &GovernanceState,
    material: &AudienceEpoch,
    recipient: &AcceptedRoomAccountAuthority,
    membership: RoomOperationId,
    space_channels: &[hub_core::ids::RoomChannelId],
) -> Result<Vec<authoring::SealedEpochKey>, ScopedRoomError> {
    let mut grants = Vec::new();
    let mut entropy = OsEntropy;
    let history = space_channels
        .iter()
        .all(|id| epoch_rotation::reads_whole_history(state, recipient.account_id(), *id))
        .then_some(material.history.as_deref())
        .flatten();
    for entry in epoch_rotation::served_devices(recipient) {
        let aad = CompactKeyGrantAad {
            version: WireVersion::new(),
            epoch_id: material.binding.epoch,
            grantor_account_id: author.account_id(),
            grantor_device_id: device.device_id(),
            grantor_device_generation: device.generation(),
            grantor_manifest_id: author.current_manifest().manifest_id,
            target_account_id: recipient.account_id(),
            target_device_id: entry.device_id,
            target_device_generation: entry.device_generation,
            target_manifest_id: recipient.current_manifest().manifest_id,
            target_encryption_key_id: derive_encryption_key_id(&entry.encryption_public_key),
            recipient_membership_operation_id: membership,
        };
        let sealed = seal_audience_root_grant(
            entry.encryption_public_key,
            &aad,
            &material.root,
            &material.key,
            history,
            &mut entropy,
        )?;
        grants.push(authoring::SealedEpochKey {
            epoch_id: material.binding.epoch,
            entry: hub_core::key_bundle::KeyBundleEntry {
                target_account_id: recipient.account_id(),
                recipient_membership_operation_id: membership,
                target_manifest_id: recipient.current_manifest().manifest_id,
                device: sealed,
            },
        });
    }
    Ok(grants)
}

#[cfg(test)]
thread_local! {
    /// Test-only: the Space-line passes an `open_audience_roots` backward walk
    /// made on this thread.
    static AUDIENCE_ROOT_CHAIN_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn note_audience_root_chain_scan() {
    AUDIENCE_ROOT_CHAIN_SCANS.with(|scans| scans.set(scans.get() + 1));
}

#[cfg(test)]
pub(super) fn audience_root_chain_scans() -> usize {
    AUDIENCE_ROOT_CHAIN_SCANS.with(std::cell::Cell::get)
}

#[cfg(test)]
mod prune_tests {
    use super::{ROOT_PART_GRACE_MS, RootLink, covered_root_parts};
    use hub_core::ids::ChannelKeyEpochId;
    use std::collections::{BTreeMap, BTreeSet};

    fn root(byte: u8) -> [u8; 32] {
        [byte; 32]
    }

    fn epoch(byte: u8) -> ChannelKeyEpochId {
        ChannelKeyEpochId::from_bytes([byte; 32])
    }

    /// Roots 1..=n, each linking to the one before it, root `k` created at
    /// `k` days.
    fn chain(n: u8) -> BTreeMap<[u8; 32], RootLink> {
        (1..=n)
            .map(|k| {
                (
                    root(k),
                    RootLink {
                        epoch_id: epoch(k),
                        previous_root_id: (k > 1).then(|| root(k - 1)),
                        created_at_ms: Some(u64::from(k) * 24 * 60 * 60 * 1_000),
                    },
                )
            })
            .collect()
    }

    /// Holders review finding 6: nothing goes without the newest root's
    /// history key (its link does not open); with it, only parts whose
    /// covering root is older than the grace go, a young one stays while the
    /// walk goes on past it, and a link that does not open to the older
    /// root's history key ends the walk.
    #[test]
    fn only_covered_parts_past_the_grace_are_pruned() {
        let links = chain(6);
        let now = 6 * 24 * 60 * 60 * 1_000 + 60 * 60 * 1_000;
        let held: BTreeSet<ChannelKeyEpochId> = (1..=6).map(epoch).collect();
        let none = covered_root_parts(&links, root(6), now, |e| held.contains(&e), |_| false);
        assert!(
            none.is_empty(),
            "nothing without the newest root's history key"
        );
        let covered = covered_root_parts(&links, root(6), now, |e| held.contains(&e), |_| true);
        // Roots 6, 5 and 4 (the covering ones of 5, 4 and 3) are younger than 72 hours;
        // 3 and 2 are older, so the parts of 2 and 1 go.
        assert_eq!(covered, vec![epoch(2), epoch(1)]);
        assert!(now - 4 * 24 * 60 * 60 * 1_000 <= ROOT_PART_GRACE_MS);
        // Root 2's link does not open to root 1's history key: root 1 stays.
        let covered = covered_root_parts(
            &links,
            root(6),
            now,
            |e| held.contains(&e),
            |current| current != root(2),
        );
        assert_eq!(covered, vec![epoch(2)]);
    }

    /// SD-11: root 3 was sealed by a rotator without root 2's history key: its link opens to
    /// (root 2 key, None), so root 2's own part holds the only history key that opens root 1.
    #[test]
    fn a_link_without_the_previous_history_key_must_not_cover_older_roots() {
        let links = chain(3);
        let now = 10 * 24 * 60 * 60 * 1_000;
        let held: BTreeSet<ChannelKeyEpochId> = (1..=3).map(epoch).collect();
        let covered = covered_root_parts(
            &links,
            root(3),
            now,
            |e| held.contains(&e),
            |current| current != root(3),
        );
        assert!(
            covered.is_empty(),
            "nothing is covered by a link that carries no history key"
        );
    }

    /// The walk stops at the first older root whose part is gone, so over a
    /// Space's life each part is asked about once.
    #[test]
    fn the_walk_stops_at_the_first_part_already_gone() {
        let links = chain(40);
        let now = 40 * 24 * 60 * 60 * 1_000;
        let held: BTreeSet<ChannelKeyEpochId> = (35..=40).map(epoch).collect();
        let mut asked = 0;
        let covered = covered_root_parts(
            &links,
            root(40),
            now,
            |e| {
                asked += 1;
                held.contains(&e)
            },
            |_| true,
        );
        // Root 37 covered 36 exactly 72 hours ago: not past the grace yet.
        assert_eq!(covered, vec![epoch(35)]);
        assert_eq!(asked, 6, "roots 39 down to 34, then it stops");
    }
}
