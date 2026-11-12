//! A trusted friend's copy pulled on a working device: what it would add, and the merge that adds
//! only that.
//!
//! The merge itself is the ordinary adoption, so every record joins under the latest-state rules
//! and nothing this device holds is removed: a Space or a friend only here stays. What the copy
//! "adds" is read before anything merges, by the rules the merge applies:
//! - **A friend** the copy lists as accepted comes back unless this device already has them as a
//!   friend or blocked, or already holds every relationship event the copy carries for them. In
//!   that last case the merge brings nothing for them, so a friend removed after the copy was
//!   made stays removed (the removal is newer and held here). A copy that carries no events for a
//!   friend brings them back only when this device holds no relationship with them at all.
//! - **A Space** the copy's directory lists comes back unless this device lists it, holds the
//!   directory's leave of that membership (a Space left after the copy stays left), or shows the
//!   Space as departed or hidden here.
//!
//! Settings are the embedder's: it fills only the ones this device has not set.
use super::*;
use hub_core::{ids::RoomId, wire::ContactState};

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
    pub(super) friends: BTreeSet<AccountId>,
    pub(super) spaces: BTreeSet<RoomId>,
    /// Peers whose relationship records the copy brings nothing to: blocked here, or removed
    /// since the copy (this device holds the pair, and they neither are a friend here nor come
    /// back).
    pub(super) pairs_left_alone: BTreeSet<AccountId>,
}

impl Returning {
    pub(super) fn of(
        app: &HubApp,
        owner: AccountId,
        snapshot: &AccountStateExport,
    ) -> Result<Self, AccountBackupImportError> {
        let view = app.current_account_view(owner)?;
        let friends_here: BTreeSet<_> = view
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .filter(|contact| contact.state == ContactState::ACCEPTED)
            .map(|contact| contact.peer_account)
            .collect();
        let blocked = app.store().account_blocks(owner)?;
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
                match snapshot
                    .relationships
                    .as_slice()
                    .iter()
                    .find(|relationship| relationship.descriptor.peer_account == *peer)
                {
                    // A record this device cannot read is one the merge would refuse too.
                    Some(relationship) => app
                        .unheld_relationship_lanes(owner, relationship)
                        .is_ok_and(|lanes| !lanes.is_empty()),
                    None => matches!(app.holds_relationship(owner, *peer), Ok(false)),
                }
            })
            .collect::<BTreeSet<_>>();
        let pairs_left_alone = snapshot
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
        let directory = crate::scoped_room::local_space_directory(app).ok();
        let spaces = snapshot
            .spaces
            .as_slice()
            .iter()
            .filter(|space| {
                !directory.as_ref().is_some_and(|directory| {
                    directory
                        .entries()
                        .iter()
                        .any(|entry| entry.room_id == space.room_id)
                        || directory.has_left(space.room_id, space.membership_operation_id)
                })
            })
            .map(|space| space.room_id)
            .filter(|room| !crate::scoped_room::departed_here(app, *room))
            .collect();
        Ok(Self {
            friends,
            spaces,
            pairs_left_alone,
        })
    }
}

impl HubApp {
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
        let returning = Returning::of(self, owner, &snapshot)?;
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
                    .or_else(|| {
                        snapshot
                            .preferences
                            .nicknames
                            .as_slice()
                            .iter()
                            .find(|nickname| nickname.account_id == *peer)
                            .map(|nickname| nickname.nickname.as_str().to_owned())
                    })
                    .or_else(|| {
                        let names = snapshot.ext.contact_names.as_ref()?.as_slice();
                        names
                            .binary_search_by_key(peer, |name| name.account_id)
                            .ok()
                            .map(|index| names[index].display_name.as_str().to_owned())
                    }),
            })
            .collect();
        // Named friends first, by name.
        friends.sort_by(|a, b| {
            (a.name.is_none(), &a.name, a.account_id).cmp(&(
                b.name.is_none(),
                &b.name,
                b.account_id,
            ))
        });
        Ok(AccountBackupMergePreview {
            created_at_ms: snapshot.ext.created_at_ms,
            friends,
            spaces: returning.spaces.into_iter().collect(),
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
