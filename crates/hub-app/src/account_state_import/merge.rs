//! A trusted friend's copy pulled on a working device: what it would add, and the merge that adds
//! only that.
//!
//! The merge itself is the ordinary adoption, so every record joins under the latest-state rules
//! and nothing this device holds is removed: a Space or a friend only here stays. What the copy
//! "adds" is read before anything merges, by the rules the merge applies:
//! - **A friend** the copy lists as accepted comes back unless this device already has them as a
//!   friend or blocked, or already holds every relationship event and required cutoff proof.
//!   A verified opening can activate a parked pair even without a new event. A copy with no events for a
//!   friend brings them back only when this device holds no relationship with them at all.
//! - **A Space** the copy's directory lists comes back unless this device lists it, holds the
//!   directory's leave of that membership (a Space left after the copy stays left), or shows the
//!   Space as departed or hidden here.
//!
//! Settings are the embedder's: it fills only the ones this device has not set.
use super::*;
use crate::account_state_export::budget::radix_order;
use hub_core::{
    ids::RoomId,
    wire::{ContactState, RelationshipEventKind},
};

/// What a copy would add to this device, read under the account root before any merge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountBackupMergePreview {
    /// When the producing device sealed it; `None` for a copy without the field.
    pub created_at_ms: Option<u64>,
    /// The friends it brings back, by name.
    pub friends: Vec<BackupMergeFriend>,
    /// The Spaces it brings back.
    pub spaces: Vec<RoomId>,
    /// The copy's preferences, for the embedder's own fill-only comparison.
    pub preferences: ExportPreferences,
}

/// One friend a copy brings back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupMergeFriend {
    pub account_id: AccountId,
    /// The friend's profile name this device holds, else the copy's nickname for them.
    pub name: Option<String>,
}

/// The friends and Spaces a copy brings that this device lacks (see the module doc).
pub(super) struct Returning {
    pub(super) friends: HashSet<AccountId>,
    pub(super) repairs: HashSet<AccountId>,
    pub(super) spaces: HashSet<RoomId>,
    /// Peers whose relationship records the copy brings nothing to: blocked here, or removed
    /// since the copy (this device holds the pair, and they neither are a friend here nor come
    /// back).
    pub(super) pairs_left_alone: HashSet<AccountId>,
    /// Deliberate exclusions need no further evidence or retries.
    pub(super) excluded: HashSet<AccountId>,
}

impl Returning {
    pub(super) fn of(
        app: &HubApp,
        owner: AccountId,
        snapshot: &AccountStateExport,
        parking: &HashMap<AccountId, ParkedPair>,
        rebuilt: &freeze_openings::RebuiltFreezeOpenings,
    ) -> Result<Self, AccountBackupImportError> {
        let view = app.current_view(owner)?;
        let friends_here: HashSet<_> = view.accepted_contacts().collect();
        let blocked = app.store().account_blocks(owner)?;
        let pairs: HashMap<_, _> = snapshot
            .relationships
            .as_slice()
            .iter()
            .map(|pair| (pair.descriptor.peer_account, pair))
            .collect();
        let mut repairs = HashSet::new();
        // The newest local removal of `peer`, from this device's own lanes: a copy's acceptance
        // older than it cannot bring the friend back.
        let newest_local_removal = |peer: AccountId| -> Option<u64> {
            let mut newest = None;
            let heads = view
                .peer(peer)
                .map(|row| row.relationship_heads.as_slice())
                .unwrap_or_default();
            for head in heads {
                if head.event_account != owner || head.peer_account != peer {
                    continue;
                }
                let selector = hub_viewbase::RelationshipLaneSelector::of_trusted_head(head);
                let Ok(Some(lane)) = app.store().relationships().load_lane(owner, selector) else {
                    continue;
                };
                for event in &lane.events {
                    let body = &event.unsigned.id_body;
                    if body.event_kind == RelationshipEventKind::CONTACT_REMOVED {
                        newest = newest.max(Some(body.created_at_ms));
                    }
                }
            }
            newest
        };
        let friends = snapshot
            .contacts
            .as_slice()
            .iter()
            .filter(|contact| contact.state == ContactState::ACCEPTED)
            .map(|contact| contact.peer_account)
            .filter(|peer| {
                *peer != owner && !friends_here.contains(peer) && !blocked.contains_key(peer)
            })
            .filter(|peer| {
                match pairs.get(peer) {
                    // A record this device cannot read is one the merge would refuse too.
                    Some(relationship) => {
                        if matches!(parking.get(peer), Some(ParkedPair::Unreadable)) {
                            return false;
                        }
                        let Ok(lanes) = app.unheld_relationship_lanes(owner, relationship) else {
                            return false;
                        };
                        if lanes.is_empty() {
                            // The exact same plan authorizes writing this proof and
                            // creating recovery intent. Never widen it after approval.
                            let repairs_pair =
                                matches!(parking.get(peer), Some(ParkedPair::Known(_)))
                                    && rebuilt.unresolved.get(peer).copied().unwrap_or_default()
                                        == 0
                                    && app
                                        .missing_parked_opening(relationship, rebuilt)
                                        .unwrap_or(false);
                            if repairs_pair {
                                repairs.insert(*peer);
                            }
                            return repairs_pair;
                        }
                        // A lane this device lacks is only news when the copy accepted the
                        // peer after this device last ended the friendship; an older copy
                        // that happens to carry an event we lack is no reason to return.
                        newest_local_removal(*peer).is_none_or(|removed_at_ms| {
                            copy_has_acceptance_after(relationship, removed_at_ms)
                        })
                    }
                    None => matches!(app.holds_relationship(owner, *peer), Ok(false)),
                }
            })
            .collect::<HashSet<_>>();
        let pairs_left_alone: HashSet<_> = snapshot
            .relationships
            .as_slice()
            .iter()
            .map(|relationship| relationship.descriptor.peer_account)
            .filter(|peer| {
                blocked.contains_key(peer)
                    || (!friends_here.contains(peer)
                        && !friends.contains(peer)
                        && !matches!(app.holds_relationship(owner, *peer), Ok(false)))
            })
            .collect();
        let excluded = pairs_left_alone
            .iter()
            .copied()
            .filter(|peer| blocked.contains_key(peer) || newest_local_removal(*peer).is_some())
            .collect();
        let directory = crate::scoped_room::local_space_directory(app).ok();
        let listed: HashSet<_> = directory
            .iter()
            .flat_map(|dir| dir.entries())
            .map(|entry| entry.room_id)
            .collect();
        let spaces = snapshot
            .spaces
            .as_slice()
            .iter()
            .filter(|space| {
                !directory.as_ref().is_some_and(|directory| {
                    listed.contains(&space.room_id)
                        || directory.has_left(space.room_id, space.membership_operation_id)
                })
            })
            .map(|space| space.room_id)
            .filter(|room| !crate::scoped_room::departed_here(app, *room))
            .collect();
        Ok(Self {
            friends,
            repairs,
            spaces,
            pairs_left_alone,
            excluded,
        })
    }

    pub(super) fn require_reviewed(
        &self,
        review: &AccountBackupMergePreview,
    ) -> Result<(), AccountBackupImportError> {
        let peers: HashSet<_> = review
            .friends
            .iter()
            .map(|friend| friend.account_id)
            .collect();
        let rooms: HashSet<_> = review.spaces.iter().copied().collect();
        if !self.friends.is_subset(&peers) || self.spaces.iter().any(|room| !rooms.contains(room)) {
            return Err(AccountBackupImportError::Changed);
        }
        Ok(())
    }
}

/// Whether `relationship` carries an acceptance created after `removed_at_ms`: the copy's own
/// proof that the friendship was made again after this device ended it.
fn copy_has_acceptance_after(relationship: &ExportRelationship, removed_at_ms: u64) -> bool {
    relationship
        .records
        .as_slice()
        .iter()
        .filter(|record| {
            record.record_kind
                == hub_core::relationship_publication::RelationshipDocumentRecordKind::RELATIONSHIP_EVENT
        })
        .filter_map(|record| {
            decode_canonical_body::<hub_core::relationship::SignedRelationshipEvent>(
                record.value.as_slice(),
            )
            .ok()
        })
        .any(|event| {
            let body = event.unsigned.id_body;
            body.event_kind == RelationshipEventKind::CONTACT_ACCEPTED
                && body.created_at_ms > removed_at_ms
        })
}

impl HubApp {
    fn preview_returning(
        &self,
        owner: AccountId,
        snapshot: &AccountStateExport,
    ) -> Result<Returning, AccountBackupImportError> {
        let parking = load_parking(self.store(), owner, snapshot.relationships.as_slice())?;
        let evidence = self.backup_adoption_evidence(owner);
        let rebuilt = freeze_openings::rebuild(
            owner,
            evidence.as_ref().map(|evidence| &evidence.governance),
            snapshot.relationships.as_slice(),
        );
        Returning::of(self, owner, snapshot, &parking, &rebuilt)
    }

    pub(crate) fn check_merge_preview(
        &self,
        root: &RootVaultSession,
        blob: &[u8],
        review: &AccountBackupMergePreview,
    ) -> Result<(), AccountBackupImportError> {
        let opened = self.open_backup(root, blob)?;
        self.preview_returning(opened.identity.account_id(), &opened.snapshot)?
            .require_reviewed(review)
    }

    /// What `blob`, a copy of this account's backup, would add to this device: verified and
    /// decrypted under `root`, read by the merge's own rules, and nothing written.
    pub fn preview_account_backup_merge(
        &self,
        root: &RootVaultSession,
        blob: &[u8],
    ) -> Result<AccountBackupMergePreview, AccountBackupImportError> {
        let OpenedBackup {
            identity, snapshot, ..
        } = self.open_backup(root, blob)?;
        let owner = identity.account_id();
        let returning = self.preview_returning(owner, &snapshot)?;
        let nicknames: HashMap<_, _> = snapshot
            .preferences
            .nicknames
            .as_slice()
            .iter()
            .map(|nickname| (nickname.account_id, nickname.nickname.as_str()))
            .collect();
        let names: HashMap<_, _> = snapshot
            .ext
            .contact_names
            .iter()
            .flat_map(|names| names.as_slice())
            .map(|name| (name.account_id, name.display_name.as_str()))
            .collect();
        let profiles = self
            .store()
            .profile_cache()
            .get_many(owner, returning.friends.iter().copied())
            .unwrap_or_default();
        let mut friends: Vec<_> = returning
            .friends
            .iter()
            .map(|peer| BackupMergeFriend {
                account_id: *peer,
                name: profiles
                    .get(peer)
                    .map(|profile| profile.card().unsigned.display_name.as_str().to_owned())
                    .or_else(|| nicknames.get(peer).map(|name| (*name).to_owned()))
                    .or_else(|| names.get(peer).map(|name| (*name).to_owned())),
            })
            .collect();
        // Names are bounded by ExportNickname (256 bytes) or DISPLAY_NAME_BYTES.
        // Preserve byte order even for a prefix followed by embedded zeros.
        const NAME_END: usize = 1 + 256;
        const ID_START: usize = NAME_END + 2;
        radix_order(&mut friends, |friend| {
            let mut key = [0; ID_START + 32];
            key[0] = u8::from(friend.name.is_none());
            if let Some(name) = &friend.name {
                key[1..1 + name.len()].copy_from_slice(name.as_bytes());
                key[NAME_END..ID_START].copy_from_slice(&(name.len() as u16).to_be_bytes());
            }
            key[ID_START..].copy_from_slice(friend.account_id.as_bytes());
            key
        });
        let mut spaces: Vec<_> = returning.spaces.into_iter().collect();
        radix_order(&mut spaces, |id| *id.as_bytes());
        Ok(AccountBackupMergePreview {
            created_at_ms: snapshot.ext.created_at_ms,
            friends,
            spaces,
            preferences: snapshot.preferences,
        })
    }

    /// Whether this device holds a relationship document with `peer`.
    fn holds_relationship(
        &self,
        owner: AccountId,
        peer: AccountId,
    ) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        let descriptor = hub_store::RelationshipDocumentDescriptor::new(
            hub_core::document::RelationshipDocumentIdBody {
                version: hub_core::wire::WireVersion::new(),
                owner_account: owner,
                peer_account: peer,
                generation: 1,
            },
        )?;
        Ok(self
            .store()
            .documents()
            .get_relationship(&descriptor)?
            .is_some())
    }
}
