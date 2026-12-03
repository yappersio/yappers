use crate::codec::canonical_body;
use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec, LimitError},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, WireBody,
        decode_canonical_body, encode_canonical_body, extensions, private,
    },
    device_sync::SyncHeads,
    document::SyncDocumentDescriptor,
    governance::GovernanceRefs,
    hub_card::HubCard,
    ids::{
        AccountId, CatalogId, CatalogPageId, CatalogRequestId, DeviceId, DocumentId,
        IrohEndpointId, ManifestId, PeerGovernanceEvidenceSetHash,
    },
    limits::{
        ACCOUNT_DOCUMENTS_BESIDE_RELATIONSHIPS, CONTROL_PAYLOAD_BYTES, MAX_RELATIONSHIP_ROWS,
    },
    manifest::DeviceManifest,
    manifest_authority::{
        ManifestAuthorityCarrier, ManifestAuthorityPage, ManifestAuthoritySubject,
    },
    message::MessageType,
    peer_governance::MAX_PEER_GOVERNANCE_RECORDS,
    wire::{CatalogRequestNonce, DeviceCatalogKind, Ed25519Signature, WireVersion},
};

// Retained retired evidence is separately bounded in the account frontier.
// Catalog admission retains its finite live-sized transport boundary.
/// bound: live -- account documents and live relationship rows; stranger pairs are forgotten
/// and retired peers leave the catalog (A2).
pub const MAX_CATALOG_ENTRIES: usize =
    ACCOUNT_DOCUMENTS_BESIDE_RELATIONSHIPS + MAX_RELATIONSHIP_ROWS;
/// Retained catalog evidence has its own representation ceiling, independent
/// of the live relationship reservation bound.
///
/// bound: live -- account documents and live relationship rows; stranger pairs are forgotten
/// and retired peers leave the catalog (A2).
pub const MAX_CATALOG_PEERS: usize = MAX_CATALOG_ENTRIES;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_CATALOG_PAGE_ENTRIES: usize = 256;
/// Every nonempty summary/data page consumes at least one globally unique
/// bounded catalog element. The one-page empty catalog also fits this bound.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_CATALOG_PAGES: usize =
    MAX_CATALOG_PEERS + MAX_CATALOG_ENTRIES + MAX_CATALOG_MANIFESTS + MAX_CATALOG_HUB_CARDS;
/// A catalog carries some of the account's own trusted manifests and none of a peer's: a sibling
/// derives each relationship peer's history from the peer governance it refreshes. These bounds,
/// with the hub-card ones, keep one catalog exchange within the authority exchange byte limit
/// and deadline beside [`MAX_CATALOG_ENTRIES`] full entries; a responder holding more ships the
/// first that fit, in catalog order, rather than failing.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_CATALOG_MANIFESTS: usize = 256;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_CATALOG_PAGE_MANIFESTS: usize = 256;
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_CATALOG_MANIFEST_BYTES: usize = 4 * 1024 * 1024;
/// Accepted contacts' HubCards a catalog may carry on the wire at most; see
/// [`MAX_CATALOG_MANIFESTS`]. Fixed whatever the friend count: this build sends at most
/// [`CATALOG_HUB_CARDS_PER_EXCHANGE`] in one exchange, and the next exchange carries more.
///
/// bound: live -- one per live contact device or met member; freed when the contact goes.
pub const MAX_CATALOG_HUB_CARDS: usize = 4_096;
/// The hub cards this build puts in one catalog exchange.
pub const CATALOG_HUB_CARDS_PER_EXCHANGE: usize = 512;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_CATALOG_PAGE_HUB_CARDS: usize = 256;
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_CATALOG_HUB_CARD_BYTES: usize = 8 * 1024 * 1024;
/// bound: live -- bounded by live state; rows of finished or removed items are deleted.
pub const MAX_PEER_GOVERNANCE_TARGETS: usize = 4_096;
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_CATALOG_SELECTED_BODY_BYTES: usize = 262_000;
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_DEVICE_CATALOG_WIRE_BODY_BYTES: usize = MAX_CATALOG_SELECTED_BODY_BYTES
    + crate::limits::MANIFEST_AUTHORITY_CARRIER_BODY_BYTES
    + 128
    + DEVICE_CATALOG_EXTENSION_BYTES;
/// Test round #13: the contact profile cards one catalog page frame may carry, in bytes.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_CATALOG_FRAME_PROFILE_CARD_BYTES: usize = 64 * 1024;
/// The contact profile cards one catalog exchange carries at most, in bytes: 4,097 cards of the
/// largest size, and far more typical ones (a few hundred bytes each). It stays fixed whatever
/// the friend count, so one exchange keeps within the authority session; a responder leaves out
/// the cards past it, and a contact's own profile push still reaches the sibling.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_CATALOG_EXCHANGE_PROFILE_CARD_BYTES: usize =
    4_097 * (crate::limits::PROFILE_CARD_BYTES + 3);
/// The profile revisions a catalog request may name: the profile cache's per-account bound.
///
/// bound: live -- follows the live relationships; freed when a contact is removed.
pub const MAX_CATALOG_PROFILE_REVISIONS: usize = crate::limits::MAX_VISIBLE_PROFILE_ACCOUNTS;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_CATALOG_PROFILE_PAGE_ENTRIES: usize = 512;
/// Nonempty card pages consume an entry; one empty terminal page may follow them.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_CATALOG_PROFILE_PAGES: usize = MAX_CATALOG_PROFILE_REVISIONS + 1;
/// A catalog body's extension region, its length prefix and field framing included.
pub const DEVICE_CATALOG_EXTENSION_BYTES: usize = MAX_CATALOG_FRAME_PROFILE_CARD_BYTES + 64;
/// A catalog's entries in bytes: a full friend list's relationship documents (a few hundred
/// bytes each) many times over, while one exchange stays within the authority session.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_CATALOG_ID_BODY_BYTES: usize = 32 * 1024 * 1024;
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_CATALOG_ENTRY_BYTES: usize = 35_000;

pub type CatalogEntries = BoundedVec<CatalogEntry, MAX_CATALOG_ENTRIES>;
pub type CatalogPageEntries = BoundedVec<CatalogEntry, MAX_CATALOG_PAGE_ENTRIES>;
pub type CatalogManifestRefs = BoundedVec<CatalogManifestRef, MAX_CATALOG_MANIFESTS>;
pub type CatalogPageManifests = BoundedVec<DeviceManifest, MAX_CATALOG_PAGE_MANIFESTS>;
pub type CatalogHubCardRefs = BoundedVec<CatalogHubCardRef, MAX_CATALOG_HUB_CARDS>;
pub type CatalogPageHubCards = BoundedVec<HubCard, MAX_CATALOG_PAGE_HUB_CARDS>;
pub type PeerGovernanceSummaries = BoundedVec<PeerGovernanceSummary, MAX_CATALOG_PEERS>;
pub type DeviceCatalogPayload = BoundedBytes<CONTROL_PAYLOAD_BYTES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernanceSummary {
    pub version: WireVersion,
    pub peer_account: AccountId,
    pub target_manifest_id: Option<ManifestId>,
    pub target_governance_op_ids: GovernanceRefs,
    pub evidence_set_hash: PeerGovernanceEvidenceSetHash,
    pub record_count: u64,
    pub canonical_bytes: u64,
}

impl PeerGovernanceSummary {
    pub fn validate_shape(&self) -> Result<(), DeviceCatalogShapeError> {
        let has_target = self.target_manifest_id.is_some();
        if (self.record_count == 0) != (self.canonical_bytes == 0)
            || self.record_count > MAX_PEER_GOVERNANCE_RECORDS as u64
            || has_target == self.target_governance_op_ids.is_empty()
            || has_target && self.record_count == 0
            || self
                .target_manifest_id
                .is_some_and(|manifest_id| manifest_id.as_bytes().iter().all(|byte| *byte == 0))
            || self
                .target_governance_op_ids
                .as_slice()
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
        {
            return Err(DeviceCatalogShapeError::InvalidPeerGovernanceSummary);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub version: WireVersion,
    pub document_id: DocumentId,
    pub descriptor: SyncDocumentDescriptor,
    pub heads: SyncHeads,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CatalogManifestRef {
    pub account_id: AccountId,
    pub manifest_id: ManifestId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CatalogHubCardHash([u8; 32]);

impl CatalogHubCardHash {
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CatalogHubCardRef {
    pub account_id: AccountId,
    pub card_hash: CatalogHubCardHash,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogRequestUnsigned {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub requester_device_id: DeviceId,
    pub requester_device_generation: u32,
    pub requester_manifest_id: ManifestId,
    pub initiator_endpoint_id: IrohEndpointId,
    pub responder_endpoint_id: IrohEndpointId,
    pub request_nonce: CatalogRequestNonce,
    pub limit: u16,
    pub ext: CatalogRequestExtensions,
}

extensions! {
    /// A catalog request's extension region (P-FORWARD-COMPAT).
    pub struct CatalogRequestExtensions {
        /// The catalog id the requester last verified from this responder, when its own state
        /// has not changed since; the responder may then answer with one empty page that carries
        /// the same id. Ignorable: a responder that skips it sends the whole catalog, which the
        /// requester verifies as always.
        2 => known_catalog_id: CatalogId,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogRequest {
    pub version: WireVersion,
    pub request_id: CatalogRequestId,
    pub unsigned: CatalogRequestUnsigned,
    pub device_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogIdBody {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub entries: CatalogEntries,
    pub manifest_refs: CatalogManifestRefs,
    pub hub_card_refs: CatalogHubCardRefs,
    pub peer_governance_summaries: PeerGovernanceSummaries,
    pub ext: crate::codec::OpaqueExtensions,
}

/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_CATALOG_PAGE_BACKUP_STATEMENTS: usize = 64;
pub type CatalogBackupStatements =
    BoundedVec<crate::account_backup_buddy::SignedBackupTrust, MAX_CATALOG_PAGE_BACKUP_STATEMENTS>;
extensions! {
    /// Original root-signed buddy statements relayed only between own devices.
    pub struct CatalogPageExt {
        2 => backup_statements: CatalogBackupStatements,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogPageUnsigned {
    pub version: WireVersion,
    pub request_id: CatalogRequestId,
    pub request_nonce: CatalogRequestNonce,
    pub account_id: AccountId,
    pub responder_device_id: DeviceId,
    pub responder_device_generation: u32,
    pub responder_manifest_id: ManifestId,
    pub initiator_endpoint_id: IrohEndpointId,
    pub responder_endpoint_id: IrohEndpointId,
    pub catalog_id: CatalogId,
    pub page_index: u32,
    pub entries: CatalogPageEntries,
    pub manifests: CatalogPageManifests,
    pub hub_cards: CatalogPageHubCards,
    pub peer_governance_summaries: PeerGovernanceSummaries,
    pub next_cursor: Option<DocumentId>,
    pub next_manifest_cursor: Option<CatalogManifestRef>,
    pub next_hub_card_cursor: Option<CatalogHubCardRef>,
    pub complete: bool,
    pub ext: CatalogPageExt,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogPage {
    pub version: WireVersion,
    pub page_id: CatalogPageId,
    pub unsigned: CatalogPageUnsigned,
    pub responder_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceCatalogBody {
    pub version: WireVersion,
    pub kind: DeviceCatalogKind,
    pub schema_version: u16,
    pub payload: DeviceCatalogPayload,
    pub manifest_authority: Option<ManifestAuthorityCarrier>,
    pub ext: DeviceCatalogExt,
}

/// One contact's profile revision a requesting sibling already caches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CatalogProfileRevision {
    pub account_id: AccountId,
    pub manifest_generation: u32,
    pub profile_revision: u64,
}

pub type CatalogProfileRevisions =
    BoundedVec<CatalogProfileRevision, MAX_CATALOG_PROFILE_REVISIONS>;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogProfileRevisionPage {
    pub request_id: CatalogRequestId,
    pub page_index: u16,
    pub complete: bool,
    pub revisions: BoundedVec<CatalogProfileRevision, MAX_CATALOG_PROFILE_PAGE_ENTRIES>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogProfileCardPage {
    pub request_id: CatalogRequestId,
    pub page_index: u16,
    pub complete: bool,
    pub cards: BoundedVec<
        BoundedBytes<{ crate::limits::PROFILE_CARD_BYTES }>,
        MAX_CATALOG_PROFILE_PAGE_ENTRIES,
    >,
}

canonical_body!(
    CatalogProfileRevisionPage,
    "catalog-profile-revision-page-v1",
    MAX_CATALOG_FRAME_PROFILE_CARD_BYTES,
    |page: &CatalogProfileRevisionPage| {
        if (!page.complete && page.revisions.is_empty())
            || page
                .revisions
                .as_slice()
                .windows(2)
                .any(|p| p[0].account_id >= p[1].account_id)
        {
            return Err(DeviceCatalogShapeError::InvalidPage);
        }
        Ok(())
    }
);
canonical_body!(
    CatalogProfileCardPage,
    "catalog-profile-card-page-v1",
    MAX_CATALOG_FRAME_PROFILE_CARD_BYTES + 64,
    |page: &CatalogProfileCardPage| {
        if !page.complete && page.cards.is_empty() {
            return Err(DeviceCatalogShapeError::InvalidPage);
        }
        let bytes = page
            .cards
            .as_slice()
            .iter()
            .map(|c| c.len() + 3)
            .sum::<usize>();
        if bytes > MAX_CATALOG_FRAME_PROFILE_CARD_BYTES
            || page.cards.as_slice().iter().any(|c| {
                decode_canonical_body::<crate::profile_card::ProfileCard>(c.as_slice()).is_err()
            })
        {
            return Err(DeviceCatalogShapeError::InvalidPage);
        }
        Ok(())
    }
);

extensions! {
    /// Schema 2 profile negotiation. Revisions and cards travel in explicit bounded pages.
    pub struct DeviceCatalogExt {
        /// On a request: an empty vector asks for profile exchange; revision pages follow authority.
        2 => profile_revisions: CatalogProfileRevisions,
    }
}

impl CatalogRequestUnsigned {
    pub fn validate_shape(&self) -> Result<(), DeviceCatalogShapeError> {
        if self.requester_device_generation == 0
            || !(1..=256).contains(&self.limit)
            || self
                .ext
                .known_catalog_id
                .is_some_and(|catalog_id| catalog_id.as_bytes().iter().all(|byte| *byte == 0))
        {
            return Err(DeviceCatalogShapeError::InvalidRequest);
        }
        Ok(())
    }
}

impl CatalogRequest {
    pub fn validate_shape(&self) -> Result<(), DeviceCatalogShapeError> {
        self.unsigned.validate_shape()?;
        if derive_catalog_request_id(&self.unsigned)? != self.request_id {
            return Err(DeviceCatalogShapeError::IdentifierMismatch);
        }
        Ok(())
    }
}

impl CatalogIdBody {
    pub fn validate_shape(&self) -> Result<(), DeviceCatalogShapeError> {
        validate_entries(self.entries.as_slice())?;
        validate_manifest_refs(self.account_id, self.manifest_refs.as_slice())?;
        validate_hub_card_refs(self.account_id, self.hub_card_refs.as_slice())?;
        validate_summaries(self.account_id, self.peer_governance_summaries.as_slice())
    }
}

impl CatalogPageUnsigned {
    pub fn validate_shape(&self) -> Result<(), DeviceCatalogShapeError> {
        if self.responder_device_generation == 0 {
            return Err(DeviceCatalogShapeError::InvalidPage);
        }
        validate_entries(self.entries.as_slice())?;
        validate_manifests(self.account_id, self.manifests.as_slice())?;
        validate_hub_cards(self.account_id, self.hub_cards.as_slice())?;
        validate_summaries(self.account_id, self.peer_governance_summaries.as_slice())?;
        let has_backup = self
            .ext
            .backup_statements
            .as_ref()
            .is_some_and(|statements| !statements.is_empty());
        if let Some(statements) = &self.ext.backup_statements {
            let key = |statement: &crate::account_backup_buddy::SignedBackupTrust| {
                (statement.unsigned.grantor, statement.unsigned.grantee)
            };
            if statements.is_empty()
                || !statements
                    .as_slice()
                    .windows(2)
                    .all(|pair| key(&pair[0]) < key(&pair[1]))
                || statements.as_slice().iter().any(|statement| {
                    statement.unsigned.grantor != self.account_id
                        && statement.unsigned.grantee != self.account_id
                })
            {
                return Err(DeviceCatalogShapeError::InvalidPage);
            }
        }
        let populated_page_kinds = usize::from(!self.entries.is_empty())
            + usize::from(!self.manifests.is_empty())
            + usize::from(!self.hub_cards.is_empty())
            + usize::from(has_backup);
        if populated_page_kinds > 1
            || (self.page_index > 0
                && populated_page_kinds > 0
                && !self.peer_governance_summaries.is_empty())
        {
            return Err(DeviceCatalogShapeError::InvalidPage);
        }
        let last_entry = self
            .entries
            .as_slice()
            .last()
            .map(|entry| entry.document_id);
        let last_manifest = self
            .manifests
            .as_slice()
            .last()
            .map(|manifest| CatalogManifestRef {
                account_id: manifest.id_body.account_id,
                manifest_id: manifest.manifest_id,
            });
        let last_hub_card = self
            .hub_cards
            .as_slice()
            .last()
            .map(derive_catalog_hub_card_ref)
            .transpose()?;
        if self.complete {
            if self.next_cursor.is_some()
                || self.next_manifest_cursor.is_some()
                || self.next_hub_card_cursor.is_some()
                || (populated_page_kinds == 0
                    && self.page_index != 0
                    && self.peer_governance_summaries.is_empty())
            {
                return Err(DeviceCatalogShapeError::InvalidCursor);
            }
        } else {
            match (last_entry, last_manifest, last_hub_card) {
                (Some(last), None, None)
                    if self.next_cursor == Some(last)
                        && self.next_manifest_cursor.is_none()
                        && self.next_hub_card_cursor.is_none() => {}
                (None, Some(last), None)
                    if self.next_manifest_cursor == Some(last)
                        && self.next_cursor.is_none()
                        && self.next_hub_card_cursor.is_none() => {}
                (None, None, Some(last))
                    if self.next_hub_card_cursor == Some(last)
                        && self.next_cursor.is_none()
                        && self.next_manifest_cursor.is_none() => {}
                (None, None, None)
                    if (!self.peer_governance_summaries.is_empty() || has_backup)
                        && self.next_cursor.is_none()
                        && self.next_manifest_cursor.is_none()
                        && self.next_hub_card_cursor.is_none() => {}
                _ => return Err(DeviceCatalogShapeError::InvalidCursor),
            }
        }
        Ok(())
    }
}

/// Collect leading summary pages under the catalog's unchanged global bounds.
/// A historical page zero may also carry data; that closes the summary prefix.
/// Prefix validation is allowed while a transport is still receiving pages.
pub fn assemble_catalog_peer_governance_summaries(
    account_id: AccountId,
    pages: &[CatalogPage],
) -> Result<PeerGovernanceSummaries, DeviceCatalogShapeError> {
    let mut summaries = Vec::new();
    let mut target_count = 0_usize;
    let mut data_started = false;
    let mut last_peer = None;
    for (index, page) in pages.iter().enumerate() {
        let body = &page.unsigned;
        body.validate_shape()?;
        if body.account_id != account_id
            || body.page_index != index as u32
            || (index + 1 < pages.len() && body.complete)
            || (data_started && !body.peer_governance_summaries.is_empty())
        {
            return Err(DeviceCatalogShapeError::InvalidPage);
        }
        for summary in body.peer_governance_summaries.as_slice() {
            if last_peer.is_some_and(|peer| peer >= summary.peer_account) {
                return Err(DeviceCatalogShapeError::SummariesNotSortedUnique);
            }
            if summaries.len() == MAX_CATALOG_PEERS {
                return Err(DeviceCatalogShapeError::InvalidCatalog);
            }
            target_count = target_count
                .checked_add(summary.target_governance_op_ids.len())
                .filter(|count| *count <= MAX_PEER_GOVERNANCE_TARGETS)
                .ok_or(DeviceCatalogShapeError::PeerGovernanceTargetsExceeded)?;
            last_peer = Some(summary.peer_account);
            summaries.push(summary.clone());
        }
        data_started |=
            !body.entries.is_empty() || !body.manifests.is_empty() || !body.hub_cards.is_empty();
    }
    PeerGovernanceSummaries::new(summaries).map_err(|_| DeviceCatalogShapeError::InvalidCatalog)
}

impl CatalogPage {
    pub fn validate_shape(&self) -> Result<(), DeviceCatalogShapeError> {
        self.unsigned.validate_shape()?;
        if derive_catalog_page_id(&self.unsigned)? != self.page_id {
            return Err(DeviceCatalogShapeError::IdentifierMismatch);
        }
        Ok(())
    }
}

impl DeviceCatalogBody {
    pub fn from_profile_revision_page(
        page: &CatalogProfileRevisionPage,
    ) -> Result<Self, DeviceCatalogError> {
        Self::from_selected(DeviceCatalogKind::PROFILE_REVISIONS_PAGE, page, None)
    }
    pub fn from_profile_card_page(
        page: &CatalogProfileCardPage,
    ) -> Result<Self, DeviceCatalogError> {
        Self::from_selected(DeviceCatalogKind::PROFILE_CARDS_PAGE, page, None)
    }
    pub fn decode_profile_revision_page(
        &self,
    ) -> Result<CatalogProfileRevisionPage, DeviceCatalogError> {
        self.decode_selected(DeviceCatalogKind::PROFILE_REVISIONS_PAGE)
    }
    pub fn decode_profile_card_page(&self) -> Result<CatalogProfileCardPage, DeviceCatalogError> {
        self.decode_selected(DeviceCatalogKind::PROFILE_CARDS_PAGE)
    }
    pub fn from_request(
        request: &CatalogRequest,
        manifest_authority: ManifestAuthorityCarrier,
    ) -> Result<Self, DeviceCatalogError> {
        validate_request_authority(request, &manifest_authority)?;
        Self::from_selected(
            DeviceCatalogKind::REQUEST,
            request,
            Some(manifest_authority),
        )
    }

    pub fn from_page(page: &CatalogPage) -> Result<Self, DeviceCatalogError> {
        Self::from_selected(DeviceCatalogKind::PAGE, page, None)
    }

    pub fn from_manifest_authority_page(
        page: &ManifestAuthorityPage,
    ) -> Result<Self, DeviceCatalogError> {
        Self::from_selected(DeviceCatalogKind::MANIFEST_AUTHORITY_PAGE, page, None)
    }

    fn from_selected<T: CanonicalBody>(
        kind: DeviceCatalogKind,
        selected: &T,
        manifest_authority: Option<ManifestAuthorityCarrier>,
    ) -> Result<Self, DeviceCatalogError> {
        Ok(Self {
            version: WireVersion::new(),
            kind,
            schema_version: 1,
            payload: DeviceCatalogPayload::new(encode_canonical_body(selected)?)?,
            manifest_authority,
            ext: DeviceCatalogExt::default(),
        })
    }

    pub fn decode_request(&self) -> Result<CatalogRequest, DeviceCatalogError> {
        let request = self.decode_selected(DeviceCatalogKind::REQUEST)?;
        let authority = self
            .manifest_authority
            .as_ref()
            .ok_or(DeviceCatalogError::InvalidRequestAuthority)?;
        validate_request_authority(&request, authority)?;
        Ok(request)
    }

    pub fn decode_page(&self) -> Result<CatalogPage, DeviceCatalogError> {
        self.decode_selected(DeviceCatalogKind::PAGE)
    }

    pub fn decode_manifest_authority_page(
        &self,
    ) -> Result<ManifestAuthorityPage, DeviceCatalogError> {
        self.decode_selected(DeviceCatalogKind::MANIFEST_AUTHORITY_PAGE)
    }

    fn decode_selected<T: CanonicalBody>(
        &self,
        expected: DeviceCatalogKind,
    ) -> Result<T, DeviceCatalogError> {
        if self.schema_version != 1 || self.kind != expected {
            return Err(DeviceCatalogError::UnexpectedKind);
        }
        Ok(decode_canonical_body(self.payload.as_slice())?)
    }

    pub fn validate_shape(&self) -> Result<(), DeviceCatalogShapeError> {
        if self.schema_version != 1 {
            return Err(DeviceCatalogShapeError::UnsupportedVersion);
        }
        let ext_valid = self.ext.profile_revisions.as_ref().is_none_or(|revisions| {
            self.kind == DeviceCatalogKind::REQUEST && revisions.is_empty()
        });
        if !ext_valid {
            return Err(DeviceCatalogShapeError::InvalidSelectedPayload);
        }
        let valid = match self.kind {
            DeviceCatalogKind::PROFILE_REVISIONS_PAGE => {
                self.manifest_authority.is_none() && self.decode_profile_revision_page().is_ok()
            }
            DeviceCatalogKind::PROFILE_CARDS_PAGE => {
                self.manifest_authority.is_none() && self.decode_profile_card_page().is_ok()
            }
            DeviceCatalogKind::REQUEST => self.decode_request().is_ok(),
            DeviceCatalogKind::PAGE => {
                self.manifest_authority.is_none()
                    && decode_canonical_body::<CatalogPage>(self.payload.as_slice()).is_ok()
            }
            DeviceCatalogKind::MANIFEST_AUTHORITY_PAGE => {
                self.manifest_authority.is_none()
                    && decode_canonical_body::<ManifestAuthorityPage>(self.payload.as_slice())
                        .is_ok()
            }
            _ => false,
        };
        if valid {
            Ok(())
        } else {
            Err(DeviceCatalogShapeError::InvalidSelectedPayload)
        }
    }
}

fn validate_request_authority(
    request: &CatalogRequest,
    authority: &ManifestAuthorityCarrier,
) -> Result<(), DeviceCatalogError> {
    authority
        .validate_shape()
        .map_err(|_| DeviceCatalogError::InvalidRequestAuthority)?;
    let binding = &authority.binding.unsigned;
    if binding.subject != ManifestAuthoritySubject::Catalog(request.request_id)
        || binding.signer_device_id != request.unsigned.requester_device_id
        || binding.signer_device_generation != request.unsigned.requester_device_generation
        || binding.commitment.account_id != request.unsigned.account_id
        || binding.commitment.target_manifest_id != request.unsigned.requester_manifest_id
    {
        return Err(DeviceCatalogError::InvalidRequestAuthority);
    }
    Ok(())
}

pub fn derive_catalog_request_id(
    unsigned: &CatalogRequestUnsigned,
) -> Result<CatalogRequestId, DeviceCatalogShapeError> {
    let bytes =
        encode_canonical_body(unsigned).map_err(|_| DeviceCatalogShapeError::InvalidRequest)?;
    Ok(CatalogRequestId::from_bytes(blake3::derive_key(
        "hub.device-catalog-request-id.v1",
        &bytes,
    )))
}

pub fn derive_catalog_id(body: &CatalogIdBody) -> Result<CatalogId, DeviceCatalogShapeError> {
    let bytes = encode_canonical_body(body).map_err(|_| DeviceCatalogShapeError::InvalidCatalog)?;
    Ok(CatalogId::from_bytes(blake3::derive_key(
        "hub.device-catalog-id.v1",
        &bytes,
    )))
}

pub fn derive_catalog_hub_card_ref(
    card: &HubCard,
) -> Result<CatalogHubCardRef, DeviceCatalogShapeError> {
    let bytes = encode_canonical_body(card).map_err(|_| DeviceCatalogShapeError::InvalidHubCard)?;
    Ok(CatalogHubCardRef {
        account_id: card.unsigned.account_id,
        card_hash: CatalogHubCardHash::from_bytes(blake3::derive_key(
            "hub.device-catalog-hub-card-hash.v1",
            &bytes,
        )),
    })
}

pub fn derive_catalog_page_id(
    unsigned: &CatalogPageUnsigned,
) -> Result<CatalogPageId, DeviceCatalogShapeError> {
    let bytes =
        encode_canonical_body(unsigned).map_err(|_| DeviceCatalogShapeError::InvalidPage)?;
    Ok(CatalogPageId::from_bytes(blake3::derive_key(
        "hub.device-catalog-page-id.v1",
        &bytes,
    )))
}

fn validate_entries(entries: &[CatalogEntry]) -> Result<(), DeviceCatalogShapeError> {
    for entry in entries {
        let document_id =
            entry
                .descriptor
                .derive_document_id()
                .map_err(|error| match error.unknown_kind() {
                    Some(kind) => DeviceCatalogShapeError::UnknownDescriptorKind(kind),
                    None => DeviceCatalogShapeError::InvalidDescriptor,
                })?;
        if document_id != entry.document_id
            || entry
                .heads
                .as_slice()
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
        {
            return Err(DeviceCatalogShapeError::InvalidDescriptor);
        }
    }
    if entries
        .windows(2)
        .any(|pair| pair[0].document_id >= pair[1].document_id)
    {
        return Err(DeviceCatalogShapeError::DescriptorsNotSortedUnique);
    }
    Ok(())
}

/// Maps a catalog shape error to the codec's: an unknown descriptor kind makes the body
/// unknown, anything else malformed.
fn device_catalog_shape_error(
    reason: &'static str,
    error: DeviceCatalogShapeError,
) -> CanonicalShapeError {
    match error {
        DeviceCatalogShapeError::UnknownDescriptorKind(kind) => CanonicalShapeError::unknown(kind),
        _ => CanonicalShapeError::new(reason),
    }
}

/// A catalog references the account's own manifests only (see [`MAX_CATALOG_MANIFESTS`]).
fn validate_manifest_refs(
    account_id: AccountId,
    refs: &[CatalogManifestRef],
) -> Result<(), DeviceCatalogShapeError> {
    if refs.iter().any(|reference| {
        reference
            .manifest_id
            .as_bytes()
            .iter()
            .all(|byte| *byte == 0)
            || reference.account_id != account_id
    }) || refs.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(DeviceCatalogShapeError::ManifestsNotSortedUnique);
    }
    Ok(())
}

fn validate_manifests(
    account_id: AccountId,
    manifests: &[DeviceManifest],
) -> Result<(), DeviceCatalogShapeError> {
    for manifest in manifests {
        manifest
            .validate_integrity()
            .map_err(|_| DeviceCatalogShapeError::InvalidManifest)?;
        if manifest.id_body.account_id != account_id {
            return Err(DeviceCatalogShapeError::InvalidManifest);
        }
    }
    if manifests.windows(2).any(|pair| {
        (pair[0].id_body.account_id, pair[0].manifest_id)
            >= (pair[1].id_body.account_id, pair[1].manifest_id)
    }) {
        return Err(DeviceCatalogShapeError::ManifestsNotSortedUnique);
    }
    Ok(())
}

fn validate_hub_card_refs(
    account_id: AccountId,
    refs: &[CatalogHubCardRef],
) -> Result<(), DeviceCatalogShapeError> {
    if refs.iter().any(|reference| {
        reference.account_id == account_id
            || reference.card_hash.as_bytes().iter().all(|byte| *byte == 0)
    }) || refs
        .windows(2)
        .any(|pair| pair[0].account_id >= pair[1].account_id)
    {
        return Err(DeviceCatalogShapeError::HubCardsNotSortedUnique);
    }
    Ok(())
}

fn validate_hub_cards(
    account_id: AccountId,
    cards: &[HubCard],
) -> Result<(), DeviceCatalogShapeError> {
    let mut previous = None;
    let mut canonical_bytes = 0_usize;
    for card in cards {
        let bytes =
            encode_canonical_body(card).map_err(|_| DeviceCatalogShapeError::InvalidHubCard)?;
        canonical_bytes = canonical_bytes
            .checked_add(bytes.len())
            .ok_or(DeviceCatalogShapeError::HubCardBytesExceeded)?;
        if canonical_bytes > MAX_CATALOG_HUB_CARD_BYTES {
            return Err(DeviceCatalogShapeError::HubCardBytesExceeded);
        }
        let reference = CatalogHubCardRef {
            account_id: card.unsigned.account_id,
            card_hash: CatalogHubCardHash::from_bytes(blake3::derive_key(
                "hub.device-catalog-hub-card-hash.v1",
                &bytes,
            )),
        };
        if reference.account_id == account_id
            || previous
                .is_some_and(|value: CatalogHubCardRef| value.account_id >= reference.account_id)
        {
            return Err(DeviceCatalogShapeError::HubCardsNotSortedUnique);
        }
        previous = Some(reference);
    }
    Ok(())
}

fn validate_summaries(
    account_id: AccountId,
    summaries: &[PeerGovernanceSummary],
) -> Result<(), DeviceCatalogShapeError> {
    let target_count = summaries.iter().try_fold(0_usize, |total, summary| {
        summary.validate_shape()?;
        total
            .checked_add(summary.target_governance_op_ids.len())
            .ok_or(DeviceCatalogShapeError::PeerGovernanceTargetsExceeded)
    })?;
    if target_count > MAX_PEER_GOVERNANCE_TARGETS {
        return Err(DeviceCatalogShapeError::PeerGovernanceTargetsExceeded);
    }
    if summaries
        .iter()
        .any(|summary| summary.peer_account == account_id)
        || summaries
            .windows(2)
            .any(|pair| pair[0].peer_account >= pair[1].peer_account)
    {
        return Err(DeviceCatalogShapeError::SummariesNotSortedUnique);
    }
    Ok(())
}

canonical_body!(
    CatalogEntry,
    "catalog-entry-v1",
    MAX_CATALOG_ENTRY_BYTES,
    |entry: &CatalogEntry| validate_entries(std::slice::from_ref(entry))
    => |error| device_catalog_shape_error("invalid catalog-entry-v1", error)
);
canonical_body!(
    PeerGovernanceSummary,
    "peer-governance-summary-v1",
    1_200,
    PeerGovernanceSummary::validate_shape
);
canonical_body!(
    CatalogRequestUnsigned,
    "catalog-request-unsigned-v1",
    MAX_CATALOG_SELECTED_BODY_BYTES,
    CatalogRequestUnsigned::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    CatalogRequest,
    "catalog-request-v1",
    MAX_CATALOG_SELECTED_BODY_BYTES,
    CatalogRequest::validate_shape;
    nested = |value: &CatalogRequest| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    CatalogIdBody,
    "catalog-id-body-v1",
    MAX_CATALOG_ID_BODY_BYTES,
    CatalogIdBody::validate_shape
    => |error| device_catalog_shape_error("invalid catalog-id-body-v1", error);
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    CatalogPageUnsigned,
    "catalog-page-unsigned-v1",
    MAX_CATALOG_SELECTED_BODY_BYTES,
    CatalogPageUnsigned::validate_shape
    => |error| device_catalog_shape_error("invalid catalog-page-unsigned-v1", error);
    ext = DEVICE_CATALOG_EXTENSION_BYTES;
    nested = |value: &CatalogPageUnsigned| {
if let Some(statements) = &value.ext.backup_statements {
    for statement in statements.as_slice() { crate::codec::validate_nested_body(statement)?; }
}
for nested_0 in value.hub_cards.as_slice() {
crate::codec::validate_nested_body(nested_0)?;
}
Ok(())
}
);
canonical_body!(
    CatalogPage,
    "catalog-page-v1",
    MAX_CATALOG_SELECTED_BODY_BYTES,
    CatalogPage::validate_shape
    => |error| device_catalog_shape_error("invalid catalog-page-v1", error);
    nested = |value: &CatalogPage| crate::codec::validate_nested_body(&value.unsigned)
);
impl private::Sealed for DeviceCatalogBody {}
impl CanonicalBody for DeviceCatalogBody {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        if let Some(nested_0) = &value.manifest_authority {
            crate::codec::validate_nested_body(nested_0)?;
        }
        Ok(())
    }

    const BODY_NAME: &'static str = "device-catalog-body-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = MAX_DEVICE_CATALOG_WIRE_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = DEVICE_CATALOG_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !self.kind.is_known() {
            return Err(CanonicalShapeError::unknown(self.kind.code()));
        }
        DeviceCatalogBody::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid device-catalog-body-v1"))
    }
}

impl WireBody for DeviceCatalogBody {
    const MESSAGE_TYPE: MessageType = MessageType::DeviceCatalog;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DeviceCatalogShapeError {
    #[error("device catalog schema version is unsupported")]
    UnsupportedVersion,
    #[error("device catalog request is invalid")]
    InvalidRequest,
    #[error("device catalog snapshot is invalid")]
    InvalidCatalog,
    #[error("device catalog page is invalid")]
    InvalidPage,
    #[error("device catalog descriptor is invalid")]
    InvalidDescriptor,
    #[error("device catalog descriptor kind {0} is unknown to this build")]
    UnknownDescriptorKind(u16),
    #[error("device catalog descriptors are not strictly id-sorted and unique")]
    DescriptorsNotSortedUnique,
    #[error("device catalog manifest is invalid")]
    InvalidManifest,
    #[error("device catalog manifests are not strictly id-sorted and unique")]
    ManifestsNotSortedUnique,
    #[error("device catalog HubCard is invalid")]
    InvalidHubCard,
    #[error("device catalog HubCards are not strictly account-sorted and unique")]
    HubCardsNotSortedUnique,
    #[error("device catalog HubCards exceed the canonical byte budget")]
    HubCardBytesExceeded,
    #[error("peer governance summaries are not strictly peer-sorted and unique")]
    SummariesNotSortedUnique,
    #[error("peer governance summary target metadata is invalid")]
    InvalidPeerGovernanceSummary,
    #[error("peer governance summary target budget is exceeded")]
    PeerGovernanceTargetsExceeded,
    #[error("device catalog page cursor or completion marker is invalid")]
    InvalidCursor,
    #[error("device catalog derived identifier mismatches its body")]
    IdentifierMismatch,
    #[error("device catalog selected payload is invalid")]
    InvalidSelectedPayload,
}

#[derive(Debug, thiserror::Error)]
pub enum DeviceCatalogError {
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    PayloadLimit(#[from] LimitError),
    #[error("unexpected device catalog body kind")]
    UnexpectedKind,
    #[error("device catalog request manifest authority does not match the request")]
    InvalidRequestAuthority,
}
