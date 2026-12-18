//! A backup's list creates local recovery intent, never accepted relationship state. A merge
//! (`only`) restricts it to the friends the copy brings back.
use super::*;
use hub_core::{
    bounded::BoundedVec,
    friend_recovery::{RecoveryReadRequest, RecoveryReadUnsigned},
    wire::{ContactState, WireVersion},
};
use hub_crypto::{EntropySource, OsEntropy};

impl HubApp {
    pub(super) fn restore_backup_contact_list(
        &self,
        root: &RootVaultSession,
        identity: LocalIdentity,
        snapshot: &AccountStateExport,
        restored: &hub_core::account_view::AccountViewCheckpoint,
        only: Option<&HashSet<AccountId>>,
    ) -> Result<(usize, usize, usize), AccountBackupImportError> {
        let owner = identity.account_id();
        // #181: the friends' last known names, shown until their cards arrive. The copy's
        // names fill in only friends this device has none for: a name this device learned
        // (since the copy, say) is never replaced by the copy's older one, in either mode.
        // Display data only: they never outrank a card or a request's own name.
        let mut names = self.store().contact_last_known_names(owner)?;
        for name in snapshot
            .ext
            .contact_names
            .as_ref()
            .map_or(&[][..], |names| names.as_slice())
        {
            names
                .entry(name.account_id)
                .or_insert_with(|| name.display_name.as_str().to_owned());
        }
        self.store()
            .replace_contact_last_known_names(owner, &names)?;
        let mut counts = (0, 0, 0);
        let accepted: HashSet<_> = restored
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .filter(|contact| contact.state == ContactState::ACCEPTED)
            .map(|contact| contact.peer_account)
            .collect();
        let pairs: HashSet<_> = snapshot
            .relationships
            .as_slice()
            .iter()
            .map(|pair| pair.descriptor.peer_account)
            .collect();
        let routes: HashMap<_, _> = snapshot
            .contact_reachability
            .as_slice()
            .iter()
            .map(|routes| (routes.account_id, routes))
            .collect();
        for contact in snapshot.contacts.as_slice() {
            // A merge touches only the friends it brings back: a friend this device holds a
            // newer record of (removed since the copy, say) gets no recovery intent.
            if only.is_some_and(|only| !only.contains(&contact.peer_account)) {
                continue;
            }
            // BKP-03: an ignored request or a block is not a friendship to win back; its own
            // records restore it, and a recovery intent would list it as restoring.
            if matches!(contact.state, ContactState::IGNORED | ContactState::BLOCKED) {
                continue;
            }
            let accepted = accepted.contains(&contact.peer_account);
            if accepted {
                counts.0 += usize::from(contact.state == ContactState::ACCEPTED);
                if identity.kind() != hub_store::LocalIdentityKind::Restored {
                    self.store()
                        .remove_pending_backup_friend(owner, contact.peer_account)?;
                    continue;
                }
                // The signed friendship is back, but the friend still needs this
                // restored device's current authority through the normal resync request.
            }
            let failed = pairs.contains(&contact.peer_account);
            let mut requests = Vec::new();
            if let Some(routes) = routes.get(&contact.peer_account) {
                for endpoint in routes.endpoints.as_slice().iter().take(2) {
                    let mut request_id = [0; 16];
                    let mut nonce = [0; 32];
                    OsEntropy
                        .fill(&mut request_id)
                        .and_then(|()| OsEntropy.fill(&mut nonce))
                        .map_err(|error| {
                            AccountBackupImportError::Crypto(
                                hub_crypto::CryptoError::from(error).into(),
                            )
                        })?;
                    let unsigned = RecoveryReadUnsigned {
                        version: WireVersion::new(),
                        request_id,
                        account_id: owner,
                        service_endpoint_id: *endpoint,
                        claimant_endpoint_id: identity.iroh_endpoint_id(),
                        nonce,
                        expected: None,
                        after: None,
                        limit: 512,
                        ext: hub_core::friend_recovery::RecoveryReadExt {
                            friend_discovery: Some(true),
                            expires_at_ms: Some(
                                hub_core::time::unix_now_ms_saturating()
                                    + hub_core::friend_recovery::RECOVERY_REQUEST_WINDOW_MS,
                            ),
                            ..Default::default()
                        },
                    };
                    let request: RecoveryReadRequest = root
                        .root()
                        .sign_friend_recovery_read(unsigned)
                        .map_err(hub_crypto::account_backup::AccountBackupCryptoError::from)?;
                    requests.push(request);
                }
            }
            self.store().put_pending_backup_friend(
                owner,
                &hub_store::PendingBackupFriend {
                    contact: contact.clone(),
                    requests: BoundedVec::new(requests)
                        .map_err(|_| AccountBackupImportError::Malformed)?,
                    retry_at_ms: 0,
                },
            )?;
            if !accepted && contact.state == ContactState::ACCEPTED {
                if failed {
                    counts.2 += 1;
                } else {
                    counts.1 += 1;
                }
            }
        }
        self.schedule_backup_friend_resync(owner, None);
        Ok(counts)
    }

    /// BKP-03: the ignores and the owner's own buddy statements the backup carried. On a full
    /// restore an ignore keeps in force for an account this device holds no row of (its old
    /// request did not come back); a merge into a working device brings back none, so an
    /// ignore removed here stays removed. A statement counts only once its root signature
    /// verifies, and only above the one this device holds. Returns the count of
    /// ignores left out because the existing local row could not be read.
    pub(super) fn restore_backup_policies(
        &self,
        owner: AccountId,
        snapshot: &AccountStateExport,
        restored: &hub_core::account_view::AccountViewCheckpoint,
        merge: bool,
    ) -> Result<u32, AccountBackupImportError> {
        let held = &restored.snapshot.id_body.contacts;
        let ignores: BTreeMap<_, _> = snapshot
            .ext
            .ignores
            .as_ref()
            .filter(|_| !merge)
            .map_or(&[][..], |ignores| ignores.as_slice())
            .iter()
            .filter(|ignore| {
                !held
                    .as_slice()
                    .iter()
                    .any(|contact| contact.peer_account == ignore.account_id)
            })
            .map(|ignore| (ignore.account_id, ignore.ignored_at_ms))
            .collect();
        let skipped = self.store().merge_backup_ignores(owner, &ignores)?;
        for statement in snapshot
            .ext
            .buddy_trust
            .as_ref()
            .map_or(&[][..], |statements| statements.as_slice())
        {
            if statement.unsigned.grantor != owner {
                continue;
            }
            if let Err(error) = self.record_backup_trust(owner, statement) {
                tracing::warn!(%error, "backup: a carried buddy statement is left out");
            }
        }
        Ok(skipped)
    }
}
