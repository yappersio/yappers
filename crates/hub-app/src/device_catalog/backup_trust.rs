//! Buddy trust rides signed own-device catalog pages; the original root signatures remain authority.
use super::*;
use hub_core::device_catalog::{CatalogBackupStatements, MAX_CATALOG_PAGE_BACKUP_STATEMENTS};

pub(super) fn append_pages(
    app: &HubApp,
    account: AccountId,
    device: &DeviceKeyBundle,
    pages: &mut Vec<CatalogPage>,
) -> Result<(), DeviceCatalogError> {
    let mut statements: Vec<_> = app
        .store()
        .backup_buddies()
        .standings(account)?
        .into_iter()
        .flat_map(|(_, standing)| standing.own.into_iter().chain(standing.peer))
        .collect();
    if statements.is_empty() {
        return Ok(());
    }
    crate::account_state_export::budget::radix_order(&mut statements, |statement| {
        let mut key = [0; 64];
        key[..32].copy_from_slice(statement.unsigned.grantor.as_bytes());
        key[32..].copy_from_slice(statement.unsigned.grantee.as_bytes());
        key
    });
    let mut template = pages
        .pop()
        .ok_or(DeviceCatalogError::InvalidPagination)?
        .unsigned;
    if !template.entries.is_empty()
        || !template.manifests.is_empty()
        || !template.hub_cards.is_empty()
        || !template.peer_governance_summaries.is_empty()
    {
        template.complete = false;
        template.next_cursor = template
            .entries
            .as_slice()
            .last()
            .map(|entry| entry.document_id);
        template.next_manifest_cursor =
            template
                .manifests
                .as_slice()
                .last()
                .map(|manifest| CatalogManifestRef {
                    account_id: manifest.id_body.account_id,
                    manifest_id: manifest.manifest_id,
                });
        template.next_hub_card_cursor = template
            .hub_cards
            .as_slice()
            .last()
            .map(derive_catalog_hub_card_ref)
            .transpose()?;
        pages.push(device.sign_catalog_page(template.clone())?);
    }
    template.entries = BoundedVec::new(Vec::new())?;
    template.manifests = BoundedVec::new(Vec::new())?;
    template.hub_cards = BoundedVec::new(Vec::new())?;
    template.peer_governance_summaries = BoundedVec::new(Vec::new())?;
    template.next_cursor = None;
    template.next_manifest_cursor = None;
    template.next_hub_card_cursor = None;
    let count = statements
        .len()
        .div_ceil(MAX_CATALOG_PAGE_BACKUP_STATEMENTS);
    for (index, chunk) in statements
        .chunks(MAX_CATALOG_PAGE_BACKUP_STATEMENTS)
        .enumerate()
    {
        template.page_index =
            u32::try_from(pages.len()).map_err(|_| DeviceCatalogError::InvalidPagination)?;
        template.complete = index + 1 == count;
        template.ext.backup_statements = Some(CatalogBackupStatements::new(chunk.to_vec())?);
        pages.push(device.sign_catalog_page(template.clone())?);
    }
    Ok(())
}

pub(crate) fn adopt(
    app: &HubApp,
    fetched: &FetchedDeviceCatalog,
    authority: &crate::CurrentManifestAuthority,
) -> Result<bool, DeviceCatalogError> {
    require_unchanged_authority(
        app,
        authority,
        fetched.account_id(),
        fetched.requester_manifest_id(),
    )?;
    let mut changed = false;
    let result = (|| {
        for statement in fetched
            .evidence
            .pages
            .iter()
            .filter_map(|page| page.unsigned.ext.backup_statements.as_ref())
            .flat_map(|statements| statements.as_slice())
        {
            changed |= app.record_backup_trust(fetched.account_id(), statement)?
                == hub_store::BackupTrustRecordOutcome::Recorded;
        }
        Ok::<_, DeviceCatalogError>(())
    })();
    if changed {
        app.backup_buddy_wake.notify_one();
        app.notify_account_projection_changed(fetched.account_id());
    }
    result?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn off_003_catalog_pages_bound_and_retain_every_signed_statement() {
        use crate::friend_test_support::account::Account;
        use hub_core::account_backup_buddy::BackupTrustUnsigned;
        let owner = Account::new(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            211,
        );
        let root = owner.mnemonic.derive_root_signing_key().unwrap();
        for index in 1..=130u64 {
            let mut peer = [0; 32];
            peer[..8].copy_from_slice(&index.to_be_bytes());
            let statement = root
                .sign_backup_trust(BackupTrustUnsigned {
                    version: WireVersion::new(),
                    grantor: owner.id,
                    grantee: AccountId::from_bytes(peer),
                    sequence: 1,
                    granted: true,
                    ext: Default::default(),
                })
                .unwrap();
            owner
                .app
                .store()
                .backup_buddies()
                .record_trust(owner.id, &statement)
                .unwrap();
        }
        let identity = owner.app.store().local_identity().unwrap().unwrap();
        let manifest = owner.app.current_manifest_authority(owner.id).unwrap();
        let request = owner
            .device
            .sign_catalog_request(CatalogRequestUnsigned {
                version: WireVersion::new(),
                account_id: owner.id,
                requester_device_id: owner.device.device_id(),
                requester_device_generation: 1,
                requester_manifest_id: manifest.manifest().manifest_id,
                initiator_endpoint_id: identity.iroh_endpoint_id(),
                responder_endpoint_id: identity.iroh_endpoint_id(),
                request_nonce: CatalogRequestNonce::from_bytes([1; 32]),
                limit: 256,
                ext: Default::default(),
            })
            .unwrap();
        let catalog_id = derive_catalog_id(&CatalogIdBody {
            version: WireVersion::new(),
            account_id: owner.id,
            entries: BoundedVec::new(vec![]).unwrap(),
            manifest_refs: BoundedVec::new(vec![]).unwrap(),
            hub_card_refs: BoundedVec::new(vec![]).unwrap(),
            peer_governance_summaries: BoundedVec::new(vec![]).unwrap(),
            ext: Default::default(),
        })
        .unwrap();
        let mut pages = build_catalog_pages(
            &request,
            &[],
            &[],
            &[],
            &BoundedVec::new(vec![]).unwrap(),
            catalog_id,
            manifest.manifest().manifest_id,
            &owner.device,
        )
        .unwrap();
        append_pages(&owner.app, owner.id, &owner.device, &mut pages).unwrap();
        assert_eq!(pages.len(), 3);
        let mut total = 0;
        for (index, page) in pages.iter().enumerate() {
            assert_eq!(page.unsigned.page_index as usize, index);
            assert_eq!(page.unsigned.complete, index == 2);
            verify_catalog_page_signature(owner.device.signing_key().public_key(), page).unwrap();
            assert!(encode_canonical_body(page).unwrap().len() <= MAX_CATALOG_SELECTED_BODY_BYTES);
            let statements = page.unsigned.ext.backup_statements.as_ref().unwrap();
            assert!(statements.len() <= MAX_CATALOG_PAGE_BACKUP_STATEMENTS);
            total += statements.len();
        }
        assert_eq!(total, 130);
        let sibling = Account::new(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            211,
        );
        sibling
            .app
            .set_friend_backup_policy(false, || Ok(()))
            .unwrap();
        let fetched = FetchedDeviceCatalog {
            catalog_id,
            entries: Vec::new(),
            manifests: Vec::new(),
            hub_cards: Vec::new(),
            profile_cards: Vec::new(),
            peer_governance_summaries: Vec::new(),
            refresh_requirements: Vec::new(),
            evidence: PairingCatchUpEvidence {
                version: WireVersion::new(),
                request,
                pages,
            },
            unchanged: false,
        };
        let authority = sibling.app.current_manifest_authority(sibling.id).unwrap();
        assert!(adopt(&sibling.app, &fetched, &authority).unwrap());
        assert_eq!(
            sibling
                .app
                .trusted_backup_buddies(sibling.id)
                .unwrap()
                .len(),
            130
        );
        assert!(!sibling.app.friend_backup_exchange_enabled());
    }
}
