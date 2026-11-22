//! One derivation owner composes fresh or rotated discovery access for root approval.
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, OpaqueExtensions},
    mailbox::{
        allocation_binding::AllocationBindingExtensions,
        authority::{AuthorityLocator, AuthorityRoute},
        grants::{AuthorityReadGrant, GrantKind, GrantState, GrantUpdate, StoreGrantState},
        provisioning::RootSlotRoster,
        request::{RequestBootstrap, RequestEntry},
        service::StoreIntroduction,
    },
    wire::Ed25519Signature,
};
use hub_crypto::mailbox::{MailboxSecret, authority_access_hash, authority_read_id};
use hub_store::mailbox::{MailboxError, MailboxResult};

pub(super) struct DiscoverySource {
    pub(super) introduction: CanonicalBytes<StoreIntroduction, 476>,
    pub(super) ext: OpaqueExtensions,
}

pub(super) struct DiscoveryBinding {
    pub(super) authority: AuthorityLocator,
    pub(super) bootstrap: RequestBootstrap,
    pub(super) grants: BoundedVec<
        CanonicalBytes<StoreGrantState, { hub_core::mailbox::grants::STORE_GRANT_STATE_MAX_BYTES }>,
        { hub_core::mailbox::sync_types::MAX_OWNED_STORES },
    >,
}

/// Caller retains extension fields and signs the resulting bootstrap with its actual unlocked root.
#[expect(
    clippy::too_many_arguments,
    reason = "Root binds independently rotated authority and request components."
)]
pub(super) fn compose(
    authority_secret: &MailboxSecret,
    request_secret: &MailboxSecret,
    authority_epoch: u32,
    authority_key_epoch: u32,
    request_epoch: u32,
    rosters: &[CanonicalBytes<RootSlotRoster, 11368>],
    sources: Vec<DiscoverySource>,
    mut grants: Vec<
        CanonicalBytes<StoreGrantState, { hub_core::mailbox::grants::STORE_GRANT_STATE_MAX_BYTES }>,
    >,
) -> MailboxResult<DiscoveryBinding> {
    if !(1..=2).contains(&sources.len()) {
        return Err(MailboxError::InvalidInput("discovery store count"));
    }
    let mut access = Vec::new();
    let mut entries = Vec::new();
    let mut updated = Vec::new();
    for source in sources {
        let introduction = source.introduction.decode()?;
        let store = introduction.store_id;
        let roster = rosters
            .iter()
            .map(|value| value.decode())
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .find(|roster| roster.store_id == store)
            .ok_or(MailboxError::PendingAuthority)?;
        let read = authority_secret.authority_read_key(store, authority_key_epoch)?;
        let id = authority_read_id(roster.allocation, read.public_key())?;
        let decision = CanonicalBytes::from_value(&GrantUpdate {
            kind: GrantKind::AUTHORITY_READ,
            id,
            payload: BoundedBytes::new(hub_core::codec::encode_canonical_body(
                &AuthorityReadGrant {
                    id,
                    read_key: read.public_key().into_bytes(),
                    revision: 1,
                    state: GrantState::ACTIVE,
                    ext: Default::default(),
                },
            )?)
            .map_err(|_| MailboxError::InvalidInput("authority read grant"))?,
            ext: AllocationBindingExtensions::new(read.public_key().into_bytes()),
        })?;
        retain_read_decision(&mut grants, store, id, decision)?;
        access.push(
            [
                store.as_bytes().as_slice(),
                &introduction.service_key,
                id.as_bytes(),
                read.public_key().as_bytes(),
            ]
            .concat()
            .try_into()
            .map_err(|_| MailboxError::InvalidInput("authority access component"))?,
        );
        updated.push(CanonicalBytes::from_value(&AuthorityRoute {
            store: source.introduction,
            record_id: [0; 32],
            read_grant: id,
            read_seed: *read.export_seed(),
            ext: source.ext,
        })?);
        entries.push(CanonicalBytes::from_value(&RequestEntry {
            store_id: store,
            entry_id: request_secret.request_entry(store, roster.allocation, request_epoch)?,
            ext: Default::default(),
        })?);
    }
    updated.sort_by_key(|value| {
        value
            .decode()
            .and_then(|route| route.store.decode())
            .map(|intro| intro.store_id)
            .ok()
    });
    entries.sort_by_key(|value| value.decode().map(|entry| entry.store_id).ok());
    grants.sort_by_key(|value| value.decode().map(|ledger| ledger.store_id).ok());
    let authority = AuthorityLocator {
        manifest_id: [0; 32],
        revision: 0,
        plaintext_hash: [0; 32],
        seal_key: *authority_secret.authority_seal_key(authority_key_epoch)?,
        routes: BoundedVec::new(updated)
            .map_err(|_| MailboxError::InvalidInput("authority routes"))?,
        ext: Default::default(),
    };
    let bootstrap = RequestBootstrap {
        epoch: request_epoch,
        request_key: request_secret
            .request_key(request_epoch)?
            .public_key()
            .into_bytes(),
        copy_key: *request_secret.request_copy_key(request_epoch)?,
        entries: BoundedVec::new(entries)
            .map_err(|_| MailboxError::InvalidInput("request entries"))?,
        invitation_token: *request_secret.invitation(request_epoch)?,
        authority_access_hash: authority_access_hash(&authority.seal_key, &access)?,
        root_signature: Ed25519Signature::from_bytes([0; 64]),
        ext: hub_core::mailbox::request::RequestBootstrapExtensions {
            authority_epoch: Some(authority_epoch),
            ..Default::default()
        },
    };
    Ok(DiscoveryBinding {
        authority,
        bootstrap,
        grants: BoundedVec::new(grants)
            .map_err(|_| MailboxError::InvalidInput("store grant count"))?,
    })
}

fn retain_read_decision(
    grants: &mut Vec<
        CanonicalBytes<StoreGrantState, { hub_core::mailbox::grants::STORE_GRANT_STATE_MAX_BYTES }>,
    >,
    store: hub_core::mailbox::ids::StoreId,
    id: hub_core::mailbox::ids::GrantId,
    decision: CanonicalBytes<GrantUpdate, 219>,
) -> MailboxResult<()> {
    let index = grants
        .iter()
        .position(|value| value.decode().is_ok_and(|ledger| ledger.store_id == store));
    let mut ledger = index
        .and_then(|index| grants.get(index))
        .map(|value| value.decode())
        .transpose()?
        .unwrap_or(StoreGrantState {
            store_id: store,
            updates: BoundedVec::new(Vec::new())
                .map_err(|_| MailboxError::InvalidInput("grant ledger"))?,
            ext: Default::default(),
        });
    let mut decisions = ledger.updates.into_inner();
    if let Some(old) = decisions
        .iter()
        .find(|value| value.decode().is_ok_and(|value| value.id == id))
    {
        if *old != decision {
            return Err(MailboxError::Conflict);
        }
    } else {
        decisions.push(decision);
    }
    decisions.sort_by_key(|value| value.decode().map(|value| (value.kind, value.id)).ok());
    ledger.updates =
        BoundedVec::new(decisions).map_err(|_| MailboxError::InvalidInput("grant ledger"))?;
    let exact = CanonicalBytes::from_value(&ledger)?;
    if let Some(index) = index {
        *grants.get_mut(index).ok_or(MailboxError::StateChanged)? = exact;
    } else {
        grants.push(exact);
    }
    Ok(())
}
