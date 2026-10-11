//! Audit NET-02 (2026-10-11): the scoped authority contract -- how every
//! scoped protocol that moves an account's root-governance closure (the S11a
//! handshake's `AuthorityPage`s, the S27a relay's `AuthorityResponsePage`s,
//! which the S37f removal notice writes too) packs it into pages, and what
//! its receiver holds those pages to. Sender and receiver share one set of
//! bounds, in `crate::limits` beside
//! [`ROOM_SCOPED_AUTHORITY_MAX_OPERATIONS`]: before, the handshake's reader
//! stopped at 64 pages of 512 envelopes (32,768) while the writer sent
//! whatever closure the account had, up to the format's 100,000.
//!
//! ## Sending
//!
//! [`authority_pages`] packs one closure, in commitment order, greedily: a
//! page closes at [`ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPES`] envelopes
//! or before the envelope that would take it past
//! [`ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPE_BYTES`]. It refuses a
//! closure the contract does not admit -- more than
//! [`ROOM_SCOPED_AUTHORITY_MAX_OPERATIONS`] envelopes or
//! [`ROOM_SCOPED_AUTHORITY_MAX_CLOSURE_BYTES`] bytes -- before a page is
//! written. Its pages never number more than
//! [`room_scoped_authority_max_pages`] of the closure.
//!
//! ## Receiving
//!
//! [`RoomScopedAuthorityAssembly`] takes pages as they arrive and refuses at
//! the first one that breaks the contract: out of order, a commitment other
//! than the first page's, a page over either page bound, more envelopes or
//! canonical bytes than the commitment declares, a page past
//! [`room_scoped_authority_max_pages`] of the declaration, or a last page
//! short of it. Memory grows page by page and never past the declared
//! closure -- itself within the contract, as every commitment decodes only
//! within the format's bounds -- and nothing is reserved up front from what a
//! peer declares. A completed closure still faces the full validation
//! (`ManifestAuthorityCommitment::validate_envelopes`, governance replay)
//! its consumer runs.
//!
//! ## Time
//!
//! Both ends allow one closure [`room_scoped_authority_transfer_allowance`]
//! of its declared bytes on top of their fixed deadlines, the same allowance
//! for the same closure: a closure the contract admits always has the time
//! it needs at [`crate::limits::ROOM_SCOPED_AUTHORITY_MIN_RATE_BYTES_PER_SECOND`],
//! and an exchange's total deadline stays finite.

use std::time::Duration;

use crate::{
    codec::encode_canonical_body,
    governance::RootGovernanceEnvelope,
    limits::{
        ROOM_SCOPED_AUTHORITY_MAX_CLOSURE_BYTES, ROOM_SCOPED_AUTHORITY_MAX_OPERATIONS,
        ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPE_BYTES,
        ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPES, room_scoped_authority_max_pages,
        room_scoped_authority_transfer_ms,
    },
    manifest_authority::ManifestAuthorityCommitment,
};

/// Why a closure, or a page of one, falls outside the scoped authority
/// contract (module doc). The sending half refuses with the first four; the
/// receiving half with the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomScopedAuthorityContractError {
    #[error("an authority closure must hold at least one governance envelope")]
    EmptyClosure,
    #[error("an authority closure of {actual} envelopes exceeds the contract's {limit}")]
    TooManyOperations { actual: usize, limit: usize },
    #[error("an authority closure of {actual} canonical bytes exceeds the contract's {limit}")]
    TooManyBytes { actual: u64, limit: u64 },
    #[error("a governance envelope could not be measured")]
    UnmeasurableEnvelope,
    #[error("an authority page commitment is malformed or outside the contract")]
    InvalidCommitment,
    #[error("authority page {actual} arrived where page {expected} was due")]
    PageOutOfOrder { expected: u32, actual: u32 },
    #[error("an authority page commitment changed mid-exchange")]
    CommitmentChanged,
    #[error("an authority page carries no envelope")]
    EmptyPage,
    #[error("an authority page of {actual} envelopes exceeds the page bound of {limit}")]
    PageOverOperations { actual: usize, limit: usize },
    #[error("an authority page of {actual} envelope bytes exceeds the page bound of {limit}")]
    PageOverBytes { actual: u64, limit: u64 },
    #[error("authority pages carry more envelopes than their commitment declares ({declared})")]
    OperationsOverDeclared { declared: u32 },
    #[error(
        "authority pages carry more canonical bytes than their commitment declares ({declared})"
    )]
    BytesOverDeclared { declared: u32 },
    #[error("authority pages run past the {limit} pages the contract allows their commitment")]
    TooManyPages { limit: u32 },
    #[error("the last authority page left the closure short of its commitment")]
    ClosureIncomplete,
}

/// The time both ends of a scoped authority exchange allow one closure of
/// `closure_bytes` canonical bytes on top of their fixed deadlines
/// (module doc "Time").
#[must_use]
pub const fn room_scoped_authority_transfer_allowance(closure_bytes: u32) -> Duration {
    Duration::from_millis(room_scoped_authority_transfer_ms(closure_bytes))
}

/// The canonical bytes of one envelope, the measure the commitment's
/// `aggregate_closure_byte_count` sums.
fn envelope_bytes(
    envelope: &RootGovernanceEnvelope,
) -> Result<u64, RoomScopedAuthorityContractError> {
    encode_canonical_body(envelope)
        .map(|body| body.len() as u64)
        .map_err(|_| RoomScopedAuthorityContractError::UnmeasurableEnvelope)
}

/// The sending half's packing over envelope sizes alone: the length, in
/// envelopes, of every page a closure whose envelopes measure `sizes`
/// canonical bytes goes out as (module doc "Sending").
pub fn authority_page_lengths(
    sizes: &[u64],
) -> Result<Vec<usize>, RoomScopedAuthorityContractError> {
    if sizes.is_empty() {
        return Err(RoomScopedAuthorityContractError::EmptyClosure);
    }
    if sizes.len() > ROOM_SCOPED_AUTHORITY_MAX_OPERATIONS {
        return Err(RoomScopedAuthorityContractError::TooManyOperations {
            actual: sizes.len(),
            limit: ROOM_SCOPED_AUTHORITY_MAX_OPERATIONS,
        });
    }
    let total = sizes.iter().sum::<u64>();
    if total > ROOM_SCOPED_AUTHORITY_MAX_CLOSURE_BYTES as u64 {
        return Err(RoomScopedAuthorityContractError::TooManyBytes {
            actual: total,
            limit: ROOM_SCOPED_AUTHORITY_MAX_CLOSURE_BYTES as u64,
        });
    }
    let page_bytes_bound = ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPE_BYTES as u64;
    let mut lengths = Vec::new();
    let (mut length, mut bytes) = (0_usize, 0_u64);
    for &size in sizes {
        if length > 0
            && (length == ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPES
                || bytes + size > page_bytes_bound)
        {
            lengths.push(length);
            (length, bytes) = (0, 0);
        }
        length += 1;
        bytes += size;
    }
    lengths.push(length);
    // Both fit `u32`: the contract's bounds above are far below it.
    let limit = room_scoped_authority_max_pages(sizes.len() as u32, total as u32);
    if lengths.len() > limit as usize {
        return Err(RoomScopedAuthorityContractError::TooManyPages { limit });
    }
    Ok(lengths)
}

/// The sending half (module doc "Sending"): `envelopes` -- one account's
/// whole closure, in commitment order -- as the pages it goes out as.
pub fn authority_pages(
    envelopes: &[RootGovernanceEnvelope],
) -> Result<Vec<&[RootGovernanceEnvelope]>, RoomScopedAuthorityContractError> {
    let sizes = envelopes
        .iter()
        .map(envelope_bytes)
        .collect::<Result<Vec<_>, _>>()?;
    let mut rest = envelopes;
    let mut pages = Vec::new();
    for length in authority_page_lengths(&sizes)? {
        let (page, after) = rest.split_at(length);
        pages.push(page);
        rest = after;
    }
    Ok(pages)
}

/// The counting half of [`RoomScopedAuthorityAssembly`]: every bound the
/// receiving half holds pages to, over counts alone, so the contract's
/// limits are checkable at their real size without a closure that large.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoomScopedAuthorityLedger {
    /// The first page's declared envelope count and canonical bytes.
    declared: Option<(u32, u32)>,
    operations: u64,
    bytes: u64,
    next_page_index: u32,
}

impl RoomScopedAuthorityLedger {
    /// Admits one page declaring `declared_operations` envelopes and
    /// `declared_bytes` canonical bytes, carrying `page_operations` envelopes
    /// of `page_bytes` bytes: `Ok(true)` once it completed the closure,
    /// `Ok(false)` while more pages are due. A refused page changes nothing.
    pub fn admit_page(
        &mut self,
        declared_operations: u32,
        declared_bytes: u32,
        page_index: u32,
        page_operations: usize,
        page_bytes: u64,
        last: bool,
    ) -> Result<bool, RoomScopedAuthorityContractError> {
        use RoomScopedAuthorityContractError as Error;
        if page_index != self.next_page_index {
            return Err(Error::PageOutOfOrder {
                expected: self.next_page_index,
                actual: page_index,
            });
        }
        let (operations, bytes) = match self.declared {
            Some(declared) if declared != (declared_operations, declared_bytes) => {
                return Err(Error::CommitmentChanged);
            }
            Some(declared) => declared,
            None => {
                if !(1..=ROOM_SCOPED_AUTHORITY_MAX_OPERATIONS as u32).contains(&declared_operations)
                    || !(1..=ROOM_SCOPED_AUTHORITY_MAX_CLOSURE_BYTES as u32)
                        .contains(&declared_bytes)
                {
                    return Err(Error::InvalidCommitment);
                }
                (declared_operations, declared_bytes)
            }
        };
        if page_operations == 0 {
            return Err(Error::EmptyPage);
        }
        let page_bytes_bound = ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPE_BYTES as u64;
        if page_operations > ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPES {
            return Err(Error::PageOverOperations {
                actual: page_operations,
                limit: ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPES,
            });
        }
        if page_bytes > page_bytes_bound {
            return Err(Error::PageOverBytes {
                actual: page_bytes,
                limit: page_bytes_bound,
            });
        }
        let total_operations = self.operations + page_operations as u64;
        if total_operations > u64::from(operations) {
            return Err(Error::OperationsOverDeclared {
                declared: operations,
            });
        }
        let total_bytes = self.bytes + page_bytes;
        if total_bytes > u64::from(bytes) {
            return Err(Error::BytesOverDeclared { declared: bytes });
        }
        // A page short of the last promises at least one more after it.
        let limit = room_scoped_authority_max_pages(operations, bytes);
        if !last && u64::from(page_index) + 2 > u64::from(limit) {
            return Err(Error::TooManyPages { limit });
        }
        if last && (total_operations != u64::from(operations) || total_bytes != u64::from(bytes)) {
            return Err(Error::ClosureIncomplete);
        }
        self.declared = Some((operations, bytes));
        self.operations = total_operations;
        self.bytes = total_bytes;
        self.next_page_index += 1;
        Ok(last)
    }
}

/// The receiving half of the scoped authority contract (module doc
/// "Receiving"): one account closure, assembled page by page.
#[derive(Clone, Debug, Default)]
pub struct RoomScopedAuthorityAssembly {
    commitment: Option<ManifestAuthorityCommitment>,
    envelopes: Vec<RootGovernanceEnvelope>,
    ledger: RoomScopedAuthorityLedger,
}

impl RoomScopedAuthorityAssembly {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The commitment the first page declared, once one arrived.
    #[must_use]
    pub fn declared(&self) -> Option<&ManifestAuthorityCommitment> {
        self.commitment.as_ref()
    }

    /// Takes one page: the whole closure and its commitment once `last`
    /// completed it, `None` while more pages are due. A refused page leaves
    /// the assembly as it was; its owner abandons it.
    pub fn push_page(
        &mut self,
        commitment: ManifestAuthorityCommitment,
        envelopes: Vec<RootGovernanceEnvelope>,
        page_index: u32,
        last: bool,
    ) -> Result<
        Option<(ManifestAuthorityCommitment, Vec<RootGovernanceEnvelope>)>,
        RoomScopedAuthorityContractError,
    > {
        match &self.commitment {
            Some(first) if *first != commitment => {
                return Err(RoomScopedAuthorityContractError::CommitmentChanged);
            }
            Some(_) => {}
            None => commitment
                .validate_shape()
                .map_err(|_| RoomScopedAuthorityContractError::InvalidCommitment)?,
        }
        let mut page_bytes = 0_u64;
        for envelope in &envelopes {
            page_bytes += envelope_bytes(envelope)?;
        }
        let complete = self.ledger.admit_page(
            commitment.operation_count,
            commitment.aggregate_closure_byte_count,
            page_index,
            envelopes.len(),
            page_bytes,
            last,
        )?;
        self.commitment.get_or_insert(commitment);
        self.envelopes.extend(envelopes);
        if !complete {
            return Ok(None);
        }
        let commitment = self
            .commitment
            .take()
            .expect("set by the page just admitted");
        let envelopes = std::mem::take(&mut self.envelopes);
        *self = Self::default();
        Ok(Some((commitment, envelopes)))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        bounded::{BoundedBytes, BoundedVec},
        governance::{
            DeviceAuthorizedPayload, GovernanceOpIdBody, RootGovernanceUnsigned,
            derive_governance_op_id,
        },
        ids::{AccountId, DeviceId, GovernanceOpId, IrohEndpointId, MailboxInboxId, ManifestId},
        limits::ROOM_SCOPED_AUTHORITY_MAX_PAGES,
        manifest_authority::derive_manifest_authority_aggregate_closure_byte_count,
        wire::{
            Ed25519PublicKey, Ed25519Signature, GovernanceActionKind, WireVersion, X25519PublicKey,
        },
    };

    use super::*;

    const PAGE_BYTES: u64 = ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPE_BYTES as u64;
    const MAX_OPERATIONS: usize = ROOM_SCOPED_AUTHORITY_MAX_OPERATIONS;
    const MAX_BYTES: u64 = ROOM_SCOPED_AUTHORITY_MAX_CLOSURE_BYTES as u64;

    fn account() -> AccountId {
        AccountId::from_bytes([1; 32])
    }

    /// `count` structurally valid authorize envelopes of one account, one
    /// parent each, sorted by id as a commitment orders them.
    fn envelopes(count: usize) -> Vec<RootGovernanceEnvelope> {
        let version = WireVersion::new();
        let mut parent = GovernanceOpId::from_bytes([9; 32]);
        let mut envelopes = (0..count)
            .map(|index| {
                let mut device = [2_u8; 32];
                device[..8].copy_from_slice(&(index as u64 + 1).to_le_bytes());
                let payload = DeviceAuthorizedPayload {
                    version,
                    device_id: DeviceId::from_bytes(device),
                    device_generation: 1,
                    signing_public_key: Ed25519PublicKey::from_bytes([3; 32]),
                    encryption_public_key: X25519PublicKey::from_bytes([4; 32]),
                    iroh_endpoint_id: IrohEndpointId::from_bytes([6; 32]),
                    mailbox_inbox_id: MailboxInboxId::from_bytes([5; 32]),
                };
                let id_body = GovernanceOpIdBody {
                    version,
                    account_id: account(),
                    parents: BoundedVec::new(vec![parent]).unwrap(),
                    logical_height: index as u64 + 1,
                    action_kind: GovernanceActionKind::AUTHORIZE,
                    action_schema_version: 1,
                    action_payload: BoundedBytes::new(encode_canonical_body(&payload).unwrap())
                        .unwrap(),
                };
                let envelope =
                    RootGovernanceEnvelope::Root(crate::governance::GovernanceEnvelopeFields {
                        version,
                        unsigned: RootGovernanceUnsigned {
                            version,
                            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
                            id_body,
                        },
                        root_signature: Ed25519Signature::from_bytes([8; 64]),
                    });
                parent = envelope.unsigned.governance_op_id;
                envelope
            })
            .collect::<Vec<_>>();
        envelopes.sort_by_key(|envelope| envelope.unsigned.governance_op_id);
        envelopes
    }

    /// A well-formed commitment declaring `envelopes` (only its counts are
    /// checked here; the evidence hash is its consumer's to verify).
    fn commitment_for(envelopes: &[RootGovernanceEnvelope]) -> ManifestAuthorityCommitment {
        ManifestAuthorityCommitment {
            version: WireVersion::new(),
            account_id: account(),
            target_manifest_id: ManifestId::from_bytes([7; 32]),
            target_manifest_generation: 1,
            target_governance_heads: BoundedVec::new(vec![GovernanceOpId::from_bytes([9; 32])])
                .unwrap(),
            evidence_set_hash: crate::ids::ManifestAuthorityEvidenceSetHash::from_bytes([10; 32]),
            operation_count: envelopes.len() as u32,
            aggregate_closure_byte_count: derive_manifest_authority_aggregate_closure_byte_count(
                envelopes,
            )
            .unwrap(),
        }
    }

    /// Feeds `pages` to a fresh assembly as the sender sends them.
    fn assemble(
        commitment: &ManifestAuthorityCommitment,
        pages: &[&[RootGovernanceEnvelope]],
    ) -> Result<
        Option<(ManifestAuthorityCommitment, Vec<RootGovernanceEnvelope>)>,
        RoomScopedAuthorityContractError,
    > {
        let mut assembly = RoomScopedAuthorityAssembly::new();
        let mut outcome = None;
        for (index, page) in pages.iter().enumerate() {
            outcome = assembly.push_page(
                commitment.clone(),
                page.to_vec(),
                index as u32,
                index + 1 == pages.len(),
            )?;
        }
        Ok(outcome)
    }

    #[test]
    fn the_largest_closure_spans_a_bounded_number_of_pages() {
        assert_eq!(ROOM_SCOPED_AUTHORITY_MAX_OPERATIONS, 100_000);
        assert_eq!(ROOM_SCOPED_AUTHORITY_MAX_CLOSURE_BYTES, 64 * 1024 * 1024);
        assert_eq!(ROOM_SCOPED_AUTHORITY_MAX_PAGES, 708);
        assert_eq!(
            room_scoped_authority_transfer_allowance(MAX_BYTES as u32),
            Duration::from_secs(512)
        );
    }

    /// The sender's boundaries on count and bytes: exactly at each limit
    /// packs, one over is refused before any page.
    #[test]
    fn the_sender_packs_a_closure_at_the_limits_and_refuses_one_over() {
        // 100,000 envelopes summing exactly 64 MiB.
        let mut sizes = vec![MAX_BYTES / MAX_OPERATIONS as u64; MAX_OPERATIONS];
        sizes[0] += MAX_BYTES - sizes.iter().sum::<u64>();
        assert_eq!(sizes.iter().sum::<u64>(), MAX_BYTES);
        let lengths = authority_page_lengths(&sizes).expect("the largest closure packs");
        assert_eq!(lengths.iter().sum::<usize>(), MAX_OPERATIONS);
        assert!(lengths.len() <= ROOM_SCOPED_AUTHORITY_MAX_PAGES as usize);
        assert!(
            lengths.len() > 64,
            "past the old 64-page handshake bound: {}",
            lengths.len()
        );

        let mut one_too_many = sizes.clone();
        one_too_many.push(1);
        one_too_many[0] -= 1;
        assert_eq!(
            authority_page_lengths(&one_too_many),
            Err(RoomScopedAuthorityContractError::TooManyOperations {
                actual: MAX_OPERATIONS + 1,
                limit: MAX_OPERATIONS,
            })
        );
        let mut one_byte_over = sizes;
        one_byte_over[1] += 1;
        assert_eq!(
            authority_page_lengths(&one_byte_over),
            Err(RoomScopedAuthorityContractError::TooManyBytes {
                actual: MAX_BYTES + 1,
                limit: MAX_BYTES,
            })
        );
        assert_eq!(
            authority_page_lengths(&[]),
            Err(RoomScopedAuthorityContractError::EmptyClosure)
        );
    }

    /// Pages close at 512 envelopes and before the envelope that would pass
    /// the page byte bound, and stay within the page bound for the shapes
    /// that maximise it.
    #[test]
    fn the_sender_pages_by_count_and_bytes_within_the_page_bound() {
        // Small envelopes: count-closed pages of 512.
        assert_eq!(
            authority_page_lengths(&vec![200; 1_025]).unwrap(),
            [512, 512, 1]
        );
        // Each envelope just over half a page: one envelope per page, the
        // most pages bytes can force.
        let half_plus = PAGE_BYTES / 2 + 1;
        let count = (MAX_BYTES / half_plus) as usize;
        let lengths = authority_page_lengths(&vec![half_plus; count]).unwrap();
        assert_eq!(lengths.len(), count);
        assert!(
            lengths.len() as u32
                <= room_scoped_authority_max_pages(count as u32, (count as u64 * half_plus) as u32)
        );
        // Alternating large and small envelopes.
        let sizes = (0..20_000)
            .map(|index| {
                if index % 2 == 0 {
                    PAGE_BYTES / 2 + 1
                } else {
                    1
                }
            })
            .take_while({
                let mut total = 0;
                move |size| {
                    total += size;
                    total <= MAX_BYTES
                }
            })
            .collect::<Vec<_>>();
        let total = sizes.iter().sum::<u64>();
        let lengths = authority_page_lengths(&sizes).unwrap();
        assert!(
            lengths.len() as u32
                <= room_scoped_authority_max_pages(sizes.len() as u32, total as u32)
        );
        // Every page within both page bounds.
        let mut rest = &sizes[..];
        for length in lengths {
            let (page, after) = rest.split_at(length);
            assert!(length <= ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPES);
            assert!(page.iter().sum::<u64>() <= PAGE_BYTES);
            rest = after;
        }
    }

    /// The receiver's boundaries on the page count it allows a commitment:
    /// exactly the bound passes, one page more is refused at the page that
    /// would need it.
    #[test]
    fn the_receiver_allows_exactly_the_page_bound() {
        // 1,024 envelopes of 200 bytes: at most 2 + 1 + 1 = 4 pages.
        let (operations, bytes) = (1_024_u32, 1_024 * 200_u32);
        assert_eq!(room_scoped_authority_max_pages(operations, bytes), 4);
        let mut ledger = RoomScopedAuthorityLedger::default();
        for index in 0..4 {
            assert_eq!(
                ledger.admit_page(operations, bytes, index, 256, 256 * 200, index == 3),
                Ok(index == 3)
            );
        }
        // A fourth page short of the last promises a fifth.
        let mut ledger = RoomScopedAuthorityLedger::default();
        for index in 0..3 {
            assert_eq!(
                ledger.admit_page(operations, bytes, index, 200, 200 * 200, false),
                Ok(false)
            );
        }
        assert_eq!(
            ledger.admit_page(operations, bytes, 3, 200, 200 * 200, false),
            Err(RoomScopedAuthorityContractError::TooManyPages { limit: 4 })
        );
        // The largest closure: 707 pages short of the last pass, as the
        // 708th may still end it; a 708th short of the last is refused.
        let (operations, bytes) = (MAX_OPERATIONS as u32, MAX_BYTES as u32);
        let mut ledger = RoomScopedAuthorityLedger::default();
        for index in 0..707 {
            assert_eq!(
                ledger.admit_page(operations, bytes, index, 1, 1, false),
                Ok(false)
            );
        }
        assert_eq!(
            ledger.admit_page(operations, bytes, 707, 1, 1, false),
            Err(RoomScopedAuthorityContractError::TooManyPages { limit: 708 })
        );
    }

    /// The receiver's boundaries on declared count and bytes: exactly the
    /// declaration completes, one envelope or byte over is refused at the
    /// page that carries it, and a declaration over the contract at the
    /// first page.
    #[test]
    fn the_receiver_holds_pages_to_the_declared_closure() {
        let (operations, bytes) = (MAX_OPERATIONS as u32, MAX_BYTES as u32);
        let full = |pages: u32| {
            let mut ledger = RoomScopedAuthorityLedger::default();
            let per_page_operations = MAX_OPERATIONS / pages as usize;
            let per_page_bytes = MAX_BYTES / u64::from(pages);
            for index in 0..pages - 1 {
                assert_eq!(
                    ledger.admit_page(
                        operations,
                        bytes,
                        index,
                        per_page_operations,
                        per_page_bytes,
                        false
                    ),
                    Ok(false)
                );
            }
            (
                ledger,
                MAX_OPERATIONS - per_page_operations * (pages as usize - 1),
                MAX_BYTES - per_page_bytes * u64::from(pages - 1),
            )
        };
        // 100,000 envelopes and 64 MiB in 400 pages: exactly completes.
        let (mut ledger, rest_operations, rest_bytes) = full(400);
        assert_eq!(
            ledger.admit_page(operations, bytes, 399, rest_operations, rest_bytes, true),
            Ok(true)
        );
        // One envelope over the declaration.
        let (mut ledger, rest_operations, rest_bytes) = full(400);
        assert_eq!(
            ledger.admit_page(
                operations,
                bytes,
                399,
                rest_operations + 1,
                rest_bytes,
                true
            ),
            Err(RoomScopedAuthorityContractError::OperationsOverDeclared {
                declared: operations
            })
        );
        // One byte over the declaration.
        let (mut ledger, rest_operations, rest_bytes) = full(400);
        assert_eq!(
            ledger.admit_page(
                operations,
                bytes,
                399,
                rest_operations,
                rest_bytes + 1,
                true
            ),
            Err(RoomScopedAuthorityContractError::BytesOverDeclared { declared: bytes })
        );
        // Short of the declaration at the last page.
        let (mut ledger, rest_operations, rest_bytes) = full(400);
        assert_eq!(
            ledger.admit_page(
                operations,
                bytes,
                399,
                rest_operations - 1,
                rest_bytes,
                true
            ),
            Err(RoomScopedAuthorityContractError::ClosureIncomplete)
        );
        // A declaration one over the contract, either way.
        for (declared_operations, declared_bytes) in [
            (operations + 1, bytes),
            (operations, bytes + 1),
            (0, 1),
            (1, 0),
        ] {
            assert_eq!(
                RoomScopedAuthorityLedger::default().admit_page(
                    declared_operations,
                    declared_bytes,
                    0,
                    1,
                    1,
                    false
                ),
                Err(RoomScopedAuthorityContractError::InvalidCommitment)
            );
        }
        // A page over the page byte bound, or out of order, or changing the
        // declaration.
        let mut ledger = RoomScopedAuthorityLedger::default();
        assert_eq!(
            ledger.admit_page(operations, bytes, 0, 1, PAGE_BYTES + 1, false),
            Err(RoomScopedAuthorityContractError::PageOverBytes {
                actual: PAGE_BYTES + 1,
                limit: PAGE_BYTES
            })
        );
        assert_eq!(
            ledger.admit_page(operations, bytes, 0, 1, PAGE_BYTES, false),
            Ok(false)
        );
        assert_eq!(
            ledger.admit_page(operations, bytes, 2, 1, 1, false),
            Err(RoomScopedAuthorityContractError::PageOutOfOrder {
                expected: 1,
                actual: 2
            })
        );
        assert_eq!(
            ledger.admit_page(operations - 1, bytes, 1, 1, 1, false),
            Err(RoomScopedAuthorityContractError::CommitmentChanged)
        );
    }

    /// The two halves together over real envelopes: what the sender packs
    /// the receiver assembles back, byte for byte.
    #[test]
    fn a_packed_closure_assembles_back() {
        let closure = envelopes(1_300);
        let commitment = commitment_for(&closure);
        let pages = authority_pages(&closure).unwrap();
        assert_eq!(
            pages.iter().map(|page| page.len()).collect::<Vec<_>>(),
            [512, 512, 276]
        );
        let (assembled_commitment, assembled) = assemble(&commitment, &pages)
            .unwrap()
            .expect("the last page completes the closure");
        assert_eq!(assembled_commitment, commitment);
        assert_eq!(assembled, closure);
    }

    #[test]
    fn the_assembly_refuses_a_changed_commitment_and_a_short_or_long_closure() {
        let closure = envelopes(600);
        let commitment = commitment_for(&closure);
        let pages = authority_pages(&closure).unwrap();
        assert_eq!(pages.len(), 2);

        let mut assembly = RoomScopedAuthorityAssembly::new();
        assert_eq!(
            assembly.push_page(commitment.clone(), pages[0].to_vec(), 0, false),
            Ok(None)
        );
        assert_eq!(assembly.declared(), Some(&commitment));
        let mut changed = commitment.clone();
        changed.target_manifest_generation += 1;
        assert_eq!(
            assembly.push_page(changed, pages[1].to_vec(), 1, true),
            Err(RoomScopedAuthorityContractError::CommitmentChanged)
        );

        // The closure without its last envelope, declared as the whole.
        assert_eq!(
            assemble(&commitment, &[pages[0], &pages[1][..pages[1].len() - 1]]),
            Err(RoomScopedAuthorityContractError::ClosureIncomplete)
        );
        // One envelope more than declared.
        let short = commitment_for(&closure[..599]);
        assert_eq!(
            assemble(&short, &pages),
            Err(RoomScopedAuthorityContractError::OperationsOverDeclared { declared: 599 })
        );
        // A small closure split over more pages than its commitment allows.
        let small = envelopes(3);
        let small_commitment = commitment_for(&small);
        assert_eq!(
            room_scoped_authority_max_pages(3, small_commitment.aggregate_closure_byte_count),
            1
        );
        assert_eq!(
            assemble(&small_commitment, &[&small[..1], &small[1..]]),
            Err(RoomScopedAuthorityContractError::TooManyPages { limit: 1 })
        );
        assert!(
            assemble(&small_commitment, &[&small[..]])
                .unwrap()
                .is_some()
        );
    }
}
