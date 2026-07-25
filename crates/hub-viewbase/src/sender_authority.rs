use std::collections::BTreeSet;

use hub_core::{
    codec::encode_canonical_body,
    governance::GovernanceRefs,
    ids::{
        AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId, SenderAuthorityBindingId,
    },
    limits::ACTIVE_DEVICES,
    manifest::{ActiveDeviceEntry, DeviceManifest, TransportBinding},
    manifest_authority::{ManifestAuthorityCommitment, derive_receipt_authority_subject_id},
    packet::PacketEnvelope,
    receipt::Receipt,
    sender_authority::{
        AuthorityRoleSlot, SelectedTransportEvidence, SenderAuthorityBundle,
        SenderAuthorityClosureSource, SenderAuthoritySubject,
    },
};
use hub_crypto::{
    verify_governance_operation_crypto, verify_packet_signature, verify_receipt_for_manifest,
    verify_sender_authority_binding_signature, verify_transport_binding,
};

use crate::{TrustedManifestAnchor, governance::reduce_trusted_governance};

#[derive(Clone, Copy, Debug)]
pub enum PersistedPeerAuthority<'a> {
    Absent,
    Current {
        anchor: &'a TrustedManifestAnchor,
        refresh_required: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DeviceSelector {
    pub device_id: DeviceId,
    pub device_generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EndpointOwner {
    pub endpoint_id: IrohEndpointId,
    pub selector: DeviceSelector,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TransportEvidenceFingerprint([u8; 32]);

impl TransportEvidenceFingerprint {
    pub fn from_binding(binding: &TransportBinding) -> Result<Self, SenderAuthorityError> {
        let bytes =
            encode_canonical_body(binding).map_err(|_| SenderAuthorityError::Fingerprint)?;
        Ok(Self(domain_fingerprint(
            "hub.sender-authority-transport-evidence.v1",
            &bytes,
        )))
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

#[derive(Clone, Copy, Debug)]
pub enum PersistedPeerTransport<'a> {
    Absent,
    Selected(&'a TransportBinding),
    Conflicted {
        generation: u32,
        competing_fingerprints: &'a [TransportEvidenceFingerprint],
    },
}

/// One durable non-absent transport frontier record for a peer device selector.
///
/// Missing selectors represent `Absent`; callers must pass every stored record
/// for the peer so ownership can be checked as a complete bounded book.
#[derive(Clone, Copy, Debug)]
pub enum PersistedPeerTransportRecord<'a> {
    Selected {
        selector: DeviceSelector,
        binding: &'a TransportBinding,
    },
    Conflicted {
        selector: DeviceSelector,
        first: &'a TransportBinding,
        second: &'a TransportBinding,
    },
}

impl PersistedPeerTransportRecord<'_> {
    #[must_use]
    pub const fn selector(&self) -> DeviceSelector {
        match self {
            Self::Selected { selector, .. } | Self::Conflicted { selector, .. } => *selector,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PacketAuthorityContext<'a> {
    pub packet: &'a PacketEnvelope,
    pub expected_remote_peer: AccountId,
}

#[derive(Clone, Copy, Debug)]
pub struct ReceiptAuthorityContext<'a> {
    pub receipt: &'a Receipt,
    pub referenced_recipient_manifest: &'a DeviceManifest,
    pub expected_remote_peer: AccountId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectedBindingMode {
    Baseline,
    Dynamic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedBindingCandidate {
    mode: SelectedBindingMode,
    binding: TransportBinding,
}

impl SelectedBindingCandidate {
    #[must_use]
    pub const fn mode(&self) -> SelectedBindingMode {
        self.mode
    }

    #[must_use]
    pub const fn binding(&self) -> &TransportBinding {
        &self.binding
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GovernanceCasSnapshot {
    Absent,
    Current {
        manifest_id: ManifestId,
        manifest_generation: u32,
        governance_heads: GovernanceRefs,
        commitment_fingerprint: [u8; 32],
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TransportCasState {
    Absent,
    Selected(Box<TransportBinding>),
    Conflicted {
        generation: u32,
        competing_fingerprints: Vec<TransportEvidenceFingerprint>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransportCasSnapshot {
    state: TransportCasState,
    endpoint_owners: Vec<EndpointOwner>,
    fingerprint: [u8; 32],
}

impl TransportCasSnapshot {
    /// Rebuilds one selector's snapshot from a trusted peer manifest and its full durable book.
    ///
    /// Store callers must use this read-side boundary before a write transaction.
    /// It verifies selected bindings under active device keys and rejects incomplete,
    /// noncanonical, stale, or orphaned owner state before fingerprinting.
    pub fn from_persisted(
        anchor: &TrustedManifestAnchor,
        selector: DeviceSelector,
        records: &[PersistedPeerTransportRecord<'_>],
        endpoint_owners: &[EndpointOwner],
    ) -> Result<Self, SenderAuthorityError> {
        validate_persisted_transport_book(anchor, selector, records, endpoint_owners)?;
        let state = records
            .iter()
            .find(|record| record.selector() == selector)
            .map(record_transport_state)
            .transpose()?
            .unwrap_or(TransportCasState::Absent);
        Self::from_state(state, endpoint_owners.to_vec())
    }

    #[must_use]
    pub const fn fingerprint(&self) -> &[u8; 32] {
        &self.fingerprint
    }

    #[must_use]
    pub fn endpoint_owners(&self) -> &[EndpointOwner] {
        &self.endpoint_owners
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceCas {
    expected: GovernanceCasSnapshot,
    proposed: GovernanceCasSnapshot,
}

impl GovernanceCas {
    #[must_use]
    pub const fn expected(&self) -> &GovernanceCasSnapshot {
        &self.expected
    }

    #[must_use]
    pub const fn proposed(&self) -> &GovernanceCasSnapshot {
        &self.proposed
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PreparedIdentity {
    subject: SenderAuthoritySubject,
    authorship_binding_id: SenderAuthorityBindingId,
    current_binding_id: SenderAuthorityBindingId,
    authorship_signer: DeviceSelector,
    current_signer: DeviceSelector,
}

impl PreparedIdentity {
    const fn subject(&self) -> SenderAuthoritySubject {
        self.subject
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedPacketAuthority {
    identity: PreparedIdentity,
    current_manifest: DeviceManifest,
    historical_manifest: DeviceManifest,
    historical_author: ActiveDeviceEntry,
    selected_binding: SelectedBindingCandidate,
    expected_endpoint_owner: EndpointOwner,
    governance_cas: GovernanceCas,
    transport_cas: TransportCasSnapshot,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedReceiptAuthority {
    identity: PreparedIdentity,
    current_carriage_manifest: DeviceManifest,
    semantic_recipient_manifest: DeviceManifest,
    semantic_receipt_signer: ActiveDeviceEntry,
    selected_binding: SelectedBindingCandidate,
    expected_endpoint_owner: EndpointOwner,
    governance_cas: GovernanceCas,
    transport_cas: TransportCasSnapshot,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedTransportConflict {
    identity: PreparedIdentity,
    governance_cas: GovernanceCas,
    expected_transport: TransportCasSnapshot,
    selector: DeviceSelector,
    generation: u32,
    first_evidence: TransportBinding,
    second_evidence: TransportBinding,
}

macro_rules! identity_getters {
    () => {
        #[must_use]
        pub const fn subject(&self) -> SenderAuthoritySubject {
            self.identity.subject()
        }

        #[must_use]
        pub const fn authorship_binding_id(&self) -> SenderAuthorityBindingId {
            self.identity.authorship_binding_id
        }

        #[must_use]
        pub const fn current_binding_id(&self) -> SenderAuthorityBindingId {
            self.identity.current_binding_id
        }

        #[must_use]
        pub const fn authorship_signer(&self) -> DeviceSelector {
            self.identity.authorship_signer
        }

        #[must_use]
        pub const fn current_signer(&self) -> DeviceSelector {
            self.identity.current_signer
        }
    };
}

impl PreparedPacketAuthority {
    identity_getters!();

    pub fn current_manifest(&self) -> &DeviceManifest {
        &self.current_manifest
    }
    pub fn historical_manifest(&self) -> &DeviceManifest {
        &self.historical_manifest
    }
    pub fn historical_author(&self) -> &ActiveDeviceEntry {
        &self.historical_author
    }
    pub fn selected_binding(&self) -> &SelectedBindingCandidate {
        &self.selected_binding
    }
    pub const fn expected_endpoint_owner(&self) -> EndpointOwner {
        self.expected_endpoint_owner
    }
    pub const fn governance_cas(&self) -> &GovernanceCas {
        &self.governance_cas
    }
    pub const fn transport_cas(&self) -> &TransportCasSnapshot {
        &self.transport_cas
    }
}

impl PreparedReceiptAuthority {
    identity_getters!();

    pub fn current_carriage_manifest(&self) -> &DeviceManifest {
        &self.current_carriage_manifest
    }
    pub fn semantic_recipient_manifest(&self) -> &DeviceManifest {
        &self.semantic_recipient_manifest
    }
    pub fn semantic_receipt_signer(&self) -> &ActiveDeviceEntry {
        &self.semantic_receipt_signer
    }
    pub fn selected_binding(&self) -> &SelectedBindingCandidate {
        &self.selected_binding
    }
    pub const fn expected_endpoint_owner(&self) -> EndpointOwner {
        self.expected_endpoint_owner
    }
    pub const fn governance_cas(&self) -> &GovernanceCas {
        &self.governance_cas
    }
    pub const fn transport_cas(&self) -> &TransportCasSnapshot {
        &self.transport_cas
    }
}

impl PreparedTransportConflict {
    identity_getters!();

    pub const fn governance_cas(&self) -> &GovernanceCas {
        &self.governance_cas
    }
    pub const fn expected_transport(&self) -> &TransportCasSnapshot {
        &self.expected_transport
    }
    pub const fn selector(&self) -> DeviceSelector {
        self.selector
    }
    pub const fn generation(&self) -> u32 {
        self.generation
    }
    pub const fn first_evidence(&self) -> &TransportBinding {
        &self.first_evidence
    }
    pub const fn second_evidence(&self) -> &TransportBinding {
        &self.second_evidence
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SenderAuthorityEvaluation<T> {
    Admit(T),
    VerifiedTransportConflict(Box<PreparedTransportConflict>),
}

pub fn evaluate_packet_sender_authority(
    bundle: &SenderAuthorityBundle,
    closures: &[SenderAuthorityClosureSource],
    persisted_authority: PersistedPeerAuthority<'_>,
    persisted_transport: PersistedPeerTransport<'_>,
    endpoint_owners: &[EndpointOwner],
    authenticated_endpoint: IrohEndpointId,
    context: PacketAuthorityContext<'_>,
) -> Result<SenderAuthorityEvaluation<PreparedPacketAuthority>, SenderAuthorityError> {
    validate_bundle(bundle)?;
    let packet = context.packet;
    let subject = SenderAuthoritySubject::Packet(packet.packet_id);
    if bundle.roles[0].binding.unsigned.subject != subject
        || packet.from_device != bundle.roles[0].binding.unsigned.signer_device_id
        || packet.from_device_generation
            != bundle.roles[0].binding.unsigned.signer_device_generation
    {
        return Err(SenderAuthorityError::SubjectMismatch);
    }
    let evaluated = evaluate_roles(bundle, closures, persisted_authority)?;
    if packet.from_account != evaluated.historical.id_body.account_id
        || packet.from_account != evaluated.current.id_body.account_id
        || packet.from_account != context.expected_remote_peer
    {
        return Err(SenderAuthorityError::PeerAccountMismatch);
    }
    if evaluated.historical.manifest_id != packet.sender_manifest_id {
        return Err(SenderAuthorityError::HistoricalManifestMismatch);
    }
    let historical_author = active_entry(
        &evaluated.historical,
        packet.from_device,
        packet.from_device_generation,
    )?
    .clone();
    let current_author = active_entry(
        &evaluated.current,
        packet.from_device,
        packet.from_device_generation,
    )?;
    require_unchanged_historical_author(&historical_author, current_author)?;
    verify_sender_authority_binding_signature(
        historical_author.signing_public_key,
        &bundle.roles[0].binding,
    )
    .map_err(|_| SenderAuthorityError::InvalidRoleSignature)?;
    verify_packet_signature(historical_author.signing_public_key, packet)
        .map_err(|_| SenderAuthorityError::InvalidSubjectSignature)?;
    let identity = prepared_identity(bundle);
    let governance_cas = governance_cas(persisted_authority, &evaluated.current, &bundle.roles[1])?;
    match evaluate_transport(
        &bundle.roles[1],
        &evaluated.current,
        persisted_transport,
        endpoint_owners,
        authenticated_endpoint,
        &identity,
        &governance_cas,
    )? {
        TransportEvaluation::Admit(transport) => {
            Ok(SenderAuthorityEvaluation::Admit(PreparedPacketAuthority {
                identity,
                current_manifest: evaluated.current,
                historical_manifest: evaluated.historical,
                historical_author,
                selected_binding: transport.candidate,
                expected_endpoint_owner: transport.owner,
                governance_cas,
                transport_cas: transport.expected,
            }))
        }
        TransportEvaluation::Conflict(conflict) => Ok(
            SenderAuthorityEvaluation::VerifiedTransportConflict(conflict),
        ),
    }
}

pub fn evaluate_receipt_sender_authority(
    bundle: &SenderAuthorityBundle,
    closures: &[SenderAuthorityClosureSource],
    persisted_authority: PersistedPeerAuthority<'_>,
    persisted_transport: PersistedPeerTransport<'_>,
    endpoint_owners: &[EndpointOwner],
    authenticated_endpoint: IrohEndpointId,
    context: ReceiptAuthorityContext<'_>,
) -> Result<SenderAuthorityEvaluation<PreparedReceiptAuthority>, SenderAuthorityError> {
    validate_bundle(bundle)?;
    let receipt = context.receipt;
    let subject = SenderAuthoritySubject::Receipt(
        derive_receipt_authority_subject_id(receipt)
            .map_err(|_| SenderAuthorityError::SubjectMismatch)?,
    );
    if bundle.roles[0].binding.unsigned.subject != subject
        || bundle.roles[0].binding.unsigned.signer_device_id != receipt.unsigned.receiving_device
        || bundle.roles[0].binding.unsigned.signer_device_generation
            != receipt.unsigned.receiving_device_generation
        || context.referenced_recipient_manifest.manifest_id
            != receipt.unsigned.recipient_manifest_id
    {
        return Err(SenderAuthorityError::SubjectMismatch);
    }
    let evaluated = evaluate_roles(bundle, closures, persisted_authority)?;
    if receipt.unsigned.receiver_account != evaluated.historical.id_body.account_id
        || receipt.unsigned.receiver_account != evaluated.current.id_body.account_id
        || receipt.unsigned.receiver_account != context.expected_remote_peer
    {
        return Err(SenderAuthorityError::PeerAccountMismatch);
    }
    if evaluated.historical != *context.referenced_recipient_manifest {
        return Err(SenderAuthorityError::HistoricalManifestMismatch);
    }
    let receipt_signer = active_entry(
        context.referenced_recipient_manifest,
        receipt.unsigned.receiving_device,
        receipt.unsigned.receiving_device_generation,
    )?
    .clone();
    verify_sender_authority_binding_signature(
        receipt_signer.signing_public_key,
        &bundle.roles[0].binding,
    )
    .map_err(|_| SenderAuthorityError::InvalidRoleSignature)?;
    verify_receipt_for_manifest(receipt, context.referenced_recipient_manifest)
        .map_err(|_| SenderAuthorityError::InvalidSubjectSignature)?;
    let identity = prepared_identity(bundle);
    let governance_cas = governance_cas(persisted_authority, &evaluated.current, &bundle.roles[1])?;
    match evaluate_transport(
        &bundle.roles[1],
        &evaluated.current,
        persisted_transport,
        endpoint_owners,
        authenticated_endpoint,
        &identity,
        &governance_cas,
    )? {
        TransportEvaluation::Admit(transport) => {
            Ok(SenderAuthorityEvaluation::Admit(PreparedReceiptAuthority {
                identity,
                current_carriage_manifest: evaluated.current,
                semantic_recipient_manifest: context.referenced_recipient_manifest.clone(),
                semantic_receipt_signer: receipt_signer,
                selected_binding: transport.candidate,
                expected_endpoint_owner: transport.owner,
                governance_cas,
                transport_cas: transport.expected,
            }))
        }
        TransportEvaluation::Conflict(conflict) => Ok(
            SenderAuthorityEvaluation::VerifiedTransportConflict(conflict),
        ),
    }
}

fn validate_bundle(bundle: &SenderAuthorityBundle) -> Result<(), SenderAuthorityError> {
    bundle
        .validate_shape()
        .map_err(|_| SenderAuthorityError::InvalidBundle)
}

struct EvaluatedRoles {
    historical: DeviceManifest,
    current: DeviceManifest,
}

fn evaluate_roles(
    bundle: &SenderAuthorityBundle,
    closures: &[SenderAuthorityClosureSource],
    persisted: PersistedPeerAuthority<'_>,
) -> Result<EvaluatedRoles, SenderAuthorityError> {
    if closures.len() != bundle.evidence.len() {
        return Err(SenderAuthorityError::MissingClosure);
    }
    let historical = derive_role_manifest(&bundle.roles[0], bundle, closures)?;
    let current = derive_role_manifest(&bundle.roles[1], bundle, closures)?;
    if historical.id_body.account_id != current.id_body.account_id {
        return Err(SenderAuthorityError::AuthorityFork);
    }
    let historical_ids = closure_ids(&bundle.roles[0], closures)?;
    let current_ids = closure_ids(&bundle.roles[1], closures)?;
    if !historical_ids.is_subset(&current_ids) {
        return Err(SenderAuthorityError::HistoricalNotAncestor);
    }
    if let PersistedPeerAuthority::Current {
        anchor,
        refresh_required,
    } = persisted
    {
        if refresh_required {
            return Err(SenderAuthorityError::RefreshRequired);
        }
        if anchor.account_id() != current.id_body.account_id {
            return Err(SenderAuthorityError::AuthorityFork);
        }
        if anchor.manifest().id_body.generation > current.id_body.generation {
            return Err(SenderAuthorityError::AuthorityRollback);
        }
        if !anchor
            .manifest()
            .id_body
            .governance_heads
            .as_slice()
            .iter()
            .all(|head| current_ids.contains(head))
        {
            return Err(SenderAuthorityError::AuthorityFork);
        }
        if anchor.manifest().id_body.generation == current.id_body.generation
            && anchor.manifest() != &current
        {
            return Err(SenderAuthorityError::AuthorityFork);
        }
    }
    Ok(EvaluatedRoles {
        historical,
        current,
    })
}

fn derive_role_manifest(
    role: &AuthorityRoleSlot,
    bundle: &SenderAuthorityBundle,
    closures: &[SenderAuthorityClosureSource],
) -> Result<DeviceManifest, SenderAuthorityError> {
    let evidence = bundle
        .evidence
        .as_slice()
        .get(usize::from(role.governance_evidence_ref))
        .ok_or(SenderAuthorityError::MissingClosure)?;
    let source = closures
        .get(usize::from(role.governance_evidence_ref))
        .ok_or(SenderAuthorityError::MissingClosure)?;
    let refs: Vec<_> = source.iter().collect();
    if refs.is_empty()
        || refs.iter().any(|operation| {
            operation.unsigned.id_body.account_id != evidence.commitment.account_id
                || verify_governance_operation_crypto(evidence.commitment.account_id, operation)
                    .is_err()
        })
    {
        return Err(SenderAuthorityError::InvalidClosure);
    }
    let reduction = reduce_trusted_governance(evidence.commitment.account_id, &refs)
        .map_err(|_| SenderAuthorityError::InvalidClosure)?;
    if !reduction.rejected.is_empty() || !reduction.buffered.is_empty() {
        return Err(SenderAuthorityError::InvalidClosure);
    }
    let manifest = reduction
        .manifest
        .map_err(|_| SenderAuthorityError::InvalidClosure)?;
    let commitment = ManifestAuthorityCommitment::from_manifest_and_envelope_refs(&manifest, &refs)
        .map_err(|_| SenderAuthorityError::CommitmentMismatch)?;
    if commitment != evidence.commitment || role.binding.unsigned.commitment != commitment {
        return Err(SenderAuthorityError::CommitmentMismatch);
    }
    Ok(manifest)
}

fn closure_ids(
    role: &AuthorityRoleSlot,
    closures: &[SenderAuthorityClosureSource],
) -> Result<BTreeSet<GovernanceOpId>, SenderAuthorityError> {
    closures
        .get(usize::from(role.governance_evidence_ref))
        .ok_or(SenderAuthorityError::MissingClosure)
        .map(|source| {
            source
                .iter()
                .map(|operation| operation.unsigned.governance_op_id)
                .collect()
        })
}

fn active_entry(
    manifest: &DeviceManifest,
    device_id: DeviceId,
    generation: u32,
) -> Result<&ActiveDeviceEntry, SenderAuthorityError> {
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device_id && entry.device_generation == generation)
        .ok_or(SenderAuthorityError::InactiveSigner)
}

pub(crate) fn require_unchanged_historical_author(
    historical: &ActiveDeviceEntry,
    current: &ActiveDeviceEntry,
) -> Result<(), SenderAuthorityError> {
    if historical != current {
        return Err(SenderAuthorityError::HistoricalAuthorChanged);
    }
    Ok(())
}

fn prepared_identity(bundle: &SenderAuthorityBundle) -> PreparedIdentity {
    PreparedIdentity {
        subject: bundle.roles[0].binding.unsigned.subject,
        authorship_binding_id: bundle.roles[0].binding.binding_id,
        current_binding_id: bundle.roles[1].binding.binding_id,
        authorship_signer: selector(&bundle.roles[0]),
        current_signer: selector(&bundle.roles[1]),
    }
}

fn selector(role: &AuthorityRoleSlot) -> DeviceSelector {
    DeviceSelector {
        device_id: role.binding.unsigned.signer_device_id,
        device_generation: role.binding.unsigned.signer_device_generation,
    }
}

fn governance_cas(
    persisted: PersistedPeerAuthority<'_>,
    current: &DeviceManifest,
    current_role: &AuthorityRoleSlot,
) -> Result<GovernanceCas, SenderAuthorityError> {
    let expected = match persisted {
        PersistedPeerAuthority::Absent => GovernanceCasSnapshot::Absent,
        PersistedPeerAuthority::Current { anchor, .. } => {
            governance_snapshot(anchor.manifest(), None)?
        }
    };
    let proposed = governance_snapshot(current, Some(&current_role.binding.unsigned.commitment))?;
    Ok(GovernanceCas { expected, proposed })
}

fn governance_snapshot(
    manifest: &DeviceManifest,
    commitment: Option<&ManifestAuthorityCommitment>,
) -> Result<GovernanceCasSnapshot, SenderAuthorityError> {
    let commitment_bytes = match commitment {
        Some(commitment) => {
            encode_canonical_body(commitment).map_err(|_| SenderAuthorityError::Fingerprint)?
        }
        None => encode_canonical_body(manifest).map_err(|_| SenderAuthorityError::Fingerprint)?,
    };
    Ok(GovernanceCasSnapshot::Current {
        manifest_id: manifest.manifest_id,
        manifest_generation: manifest.id_body.generation,
        governance_heads: manifest.id_body.governance_heads.clone(),
        commitment_fingerprint: domain_fingerprint(
            "hub.sender-authority-governance-cas.v1",
            &commitment_bytes,
        ),
    })
}

struct AdmittedTransport {
    candidate: SelectedBindingCandidate,
    owner: EndpointOwner,
    expected: TransportCasSnapshot,
}

enum TransportEvaluation {
    Admit(Box<AdmittedTransport>),
    Conflict(Box<PreparedTransportConflict>),
}

fn evaluate_transport(
    current_role: &AuthorityRoleSlot,
    current: &DeviceManifest,
    persisted: PersistedPeerTransport<'_>,
    endpoint_owners: &[EndpointOwner],
    authenticated_endpoint: IrohEndpointId,
    identity: &PreparedIdentity,
    governance_cas: &GovernanceCas,
) -> Result<TransportEvaluation, SenderAuthorityError> {
    let signer_selector = selector(current_role);
    let signer = active_entry(
        current,
        signer_selector.device_id,
        signer_selector.device_generation,
    )?;
    verify_sender_authority_binding_signature(signer.signing_public_key, &current_role.binding)
        .map_err(|_| SenderAuthorityError::InvalidRoleSignature)?;
    let selected = current_role
        .selected_transport
        .as_ref()
        .ok_or(SenderAuthorityError::InvalidTransport)?;
    let binding = selected.binding();
    verify_active_transport_binding(signer, binding)?;
    if binding.unsigned.account_id != current.id_body.account_id
        || binding.unsigned.device_id != signer.device_id
        || binding.unsigned.device_generation != signer.device_generation
        || binding.unsigned.iroh_endpoint_id != authenticated_endpoint
    {
        return Err(SenderAuthorityError::TransportSelectorMismatch);
    }
    let expected = TransportCasSnapshot::new(persisted, endpoint_owners)?;
    reject_endpoint_conflict(
        current,
        signer_selector,
        binding,
        expected.endpoint_owners(),
    )?;

    let baseline = &signer.transport_binding;
    let mode = match selected {
        SelectedTransportEvidence::Baseline(candidate) => {
            if candidate != baseline {
                return Err(SenderAuthorityError::BaselineMismatch);
            }
            SelectedBindingMode::Baseline
        }
        SelectedTransportEvidence::Dynamic(_) => SelectedBindingMode::Dynamic,
    };
    let candidate_generation = binding.unsigned.addressing_generation;
    match persisted {
        PersistedPeerTransport::Absent => {}
        PersistedPeerTransport::Selected(high_water) => {
            validate_persisted_selector(high_water, current.id_body.account_id, signer_selector)?;
            let high_generation = high_water.unsigned.addressing_generation;
            if candidate_generation < high_generation {
                return Err(SenderAuthorityError::StaleTransport);
            }
            if candidate_generation == high_generation && binding != high_water {
                let conflict = transport_conflict(
                    identity,
                    governance_cas,
                    expected,
                    signer_selector,
                    high_water,
                    binding,
                );
                return Ok(TransportEvaluation::Conflict(Box::new(conflict)));
            }
        }
        PersistedPeerTransport::Conflicted { generation, .. } => {
            if mode != SelectedBindingMode::Dynamic || candidate_generation <= generation {
                return Err(SenderAuthorityError::TransportConflict);
            }
        }
    }

    let baseline_generation = baseline.unsigned.addressing_generation;
    if candidate_generation < baseline_generation {
        return Err(SenderAuthorityError::StaleTransport);
    }
    if candidate_generation == baseline_generation && binding != baseline {
        let conflict = transport_conflict(
            identity,
            governance_cas,
            expected,
            signer_selector,
            baseline,
            binding,
        );
        return Ok(TransportEvaluation::Conflict(Box::new(conflict)));
    }

    let owner = EndpointOwner {
        endpoint_id: binding.unsigned.iroh_endpoint_id,
        selector: signer_selector,
    };
    Ok(TransportEvaluation::Admit(Box::new(AdmittedTransport {
        candidate: SelectedBindingCandidate {
            mode,
            binding: binding.clone(),
        },
        owner,
        expected,
    })))
}

fn validate_persisted_selector(
    binding: &TransportBinding,
    account_id: AccountId,
    selector: DeviceSelector,
) -> Result<(), SenderAuthorityError> {
    if binding.unsigned.account_id != account_id
        || binding.unsigned.device_id != selector.device_id
        || binding.unsigned.device_generation != selector.device_generation
    {
        return Err(SenderAuthorityError::InvalidTransportState);
    }
    Ok(())
}

fn verify_active_transport_binding(
    active: &ActiveDeviceEntry,
    binding: &TransportBinding,
) -> Result<(), SenderAuthorityError> {
    verify_transport_binding(active.signing_public_key, binding)
        .map(|_| ())
        .map_err(|_| SenderAuthorityError::InvalidTransportSignature)
}

fn reject_endpoint_conflict(
    current: &DeviceManifest,
    selector: DeviceSelector,
    binding: &TransportBinding,
    owners: &[EndpointOwner],
) -> Result<(), SenderAuthorityError> {
    if current
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id != selector.device_id
                && entry.transport_binding.unsigned.iroh_endpoint_id
                    == binding.unsigned.iroh_endpoint_id
        })
        || owners.iter().any(|owner| {
            owner.endpoint_id == binding.unsigned.iroh_endpoint_id && owner.selector != selector
        })
    {
        return Err(SenderAuthorityError::EndpointConflict);
    }
    Ok(())
}

fn transport_conflict(
    identity: &PreparedIdentity,
    governance_cas: &GovernanceCas,
    expected_transport: TransportCasSnapshot,
    selector: DeviceSelector,
    first: &TransportBinding,
    second: &TransportBinding,
) -> PreparedTransportConflict {
    PreparedTransportConflict {
        identity: identity.clone(),
        governance_cas: governance_cas.clone(),
        expected_transport,
        selector,
        generation: second.unsigned.addressing_generation,
        first_evidence: first.clone(),
        second_evidence: second.clone(),
    }
}

impl TransportCasSnapshot {
    fn new(
        persisted: PersistedPeerTransport<'_>,
        endpoint_owners: &[EndpointOwner],
    ) -> Result<Self, SenderAuthorityError> {
        let endpoint_owners = normalize_endpoint_owners(endpoint_owners)?;
        let state = match persisted {
            PersistedPeerTransport::Absent => TransportCasState::Absent,
            PersistedPeerTransport::Selected(binding) => {
                TransportCasState::Selected(Box::new(binding.clone()))
            }
            PersistedPeerTransport::Conflicted {
                generation,
                competing_fingerprints,
            } => {
                if generation == 0
                    || competing_fingerprints.len() < 2
                    || competing_fingerprints
                        .windows(2)
                        .any(|pair| pair[0] >= pair[1])
                {
                    return Err(SenderAuthorityError::InvalidTransportState);
                }
                TransportCasState::Conflicted {
                    generation,
                    competing_fingerprints: competing_fingerprints.to_vec(),
                }
            }
        };
        Self::from_state(state, endpoint_owners)
    }

    fn from_state(
        state: TransportCasState,
        endpoint_owners: Vec<EndpointOwner>,
    ) -> Result<Self, SenderAuthorityError> {
        let bytes = transport_snapshot_bytes(&state, &endpoint_owners)?;
        Ok(Self {
            state,
            endpoint_owners,
            fingerprint: domain_fingerprint(
                "hub.sender-authority-transport-cas-snapshot.v1",
                &bytes,
            ),
        })
    }
}

fn validate_persisted_transport_book(
    anchor: &TrustedManifestAnchor,
    selector: DeviceSelector,
    records: &[PersistedPeerTransportRecord<'_>],
    endpoint_owners: &[EndpointOwner],
) -> Result<(), SenderAuthorityError> {
    if records.len() > ACTIVE_DEVICES || endpoint_owners.len() > ACTIVE_DEVICES {
        return Err(SenderAuthorityError::InvalidTransportState);
    }
    active_entry(
        anchor.manifest(),
        selector.device_id,
        selector.device_generation,
    )
    .map_err(|_| SenderAuthorityError::InvalidTransportState)?;
    validate_canonical_endpoint_owners(endpoint_owners)?;
    if records
        .windows(2)
        .any(|pair| pair[0].selector() >= pair[1].selector())
    {
        return Err(SenderAuthorityError::InvalidTransportState);
    }

    let mut expected_owners = Vec::with_capacity(records.len());
    for record in records {
        let active = active_entry(
            anchor.manifest(),
            record.selector().device_id,
            record.selector().device_generation,
        )
        .map_err(|_| SenderAuthorityError::InvalidTransportState)?;
        match record {
            PersistedPeerTransportRecord::Selected { selector, binding } => {
                validate_persisted_selected_binding(anchor, *selector, binding, active)?;
                expected_owners.push(EndpointOwner {
                    endpoint_id: binding.unsigned.iroh_endpoint_id,
                    selector: *selector,
                });
            }
            PersistedPeerTransportRecord::Conflicted {
                selector,
                first,
                second,
            } => validate_persisted_conflict(anchor, *selector, first, second, active)?,
        }
    }
    validate_canonical_endpoint_owners(&expected_owners)?;
    if expected_owners != endpoint_owners {
        return Err(SenderAuthorityError::InvalidEndpointOwners);
    }
    Ok(())
}

fn validate_persisted_selected_binding(
    anchor: &TrustedManifestAnchor,
    selector: DeviceSelector,
    binding: &TransportBinding,
    active: &ActiveDeviceEntry,
) -> Result<(), SenderAuthorityError> {
    validate_persisted_binding(anchor, selector, binding, active)?;
    let baseline = &active.transport_binding;
    if binding.unsigned.addressing_generation < baseline.unsigned.addressing_generation
        || binding.unsigned.addressing_generation == baseline.unsigned.addressing_generation
            && binding != baseline
    {
        return Err(SenderAuthorityError::InvalidTransportState);
    }
    Ok(())
}

fn validate_persisted_conflict(
    anchor: &TrustedManifestAnchor,
    selector: DeviceSelector,
    first: &TransportBinding,
    second: &TransportBinding,
    active: &ActiveDeviceEntry,
) -> Result<(), SenderAuthorityError> {
    validate_persisted_binding(anchor, selector, first, active)?;
    validate_persisted_binding(anchor, selector, second, active)?;
    let generation = first.unsigned.addressing_generation;
    let baseline = &active.transport_binding;
    if generation != second.unsigned.addressing_generation
        || generation < baseline.unsigned.addressing_generation
        || generation == baseline.unsigned.addressing_generation
            && first != baseline
            && second != baseline
        || TransportEvidenceFingerprint::from_binding(first)?
            >= TransportEvidenceFingerprint::from_binding(second)?
    {
        return Err(SenderAuthorityError::InvalidTransportState);
    }
    Ok(())
}

fn validate_persisted_binding(
    anchor: &TrustedManifestAnchor,
    selector: DeviceSelector,
    binding: &TransportBinding,
    active: &ActiveDeviceEntry,
) -> Result<(), SenderAuthorityError> {
    validate_persisted_selector(binding, anchor.account_id(), selector)?;
    binding
        .unsigned
        .validate_hint_order()
        .map_err(|_| SenderAuthorityError::InvalidTransportState)?;
    verify_active_transport_binding(active, binding)?;
    Ok(())
}

fn record_transport_state(
    record: &PersistedPeerTransportRecord<'_>,
) -> Result<TransportCasState, SenderAuthorityError> {
    match record {
        PersistedPeerTransportRecord::Selected { binding, .. } => {
            Ok(TransportCasState::Selected(Box::new((*binding).clone())))
        }
        PersistedPeerTransportRecord::Conflicted { first, second, .. } => {
            let mut competing_fingerprints = [
                TransportEvidenceFingerprint::from_binding(first)?,
                TransportEvidenceFingerprint::from_binding(second)?,
            ];
            competing_fingerprints.sort_unstable();
            Ok(TransportCasState::Conflicted {
                generation: first.unsigned.addressing_generation,
                competing_fingerprints: competing_fingerprints.to_vec(),
            })
        }
    }
}

fn validate_canonical_endpoint_owners(
    endpoint_owners: &[EndpointOwner],
) -> Result<(), SenderAuthorityError> {
    if endpoint_owners
        .iter()
        .any(|owner| owner.selector.device_generation == 0)
        || endpoint_owners
            .windows(2)
            .any(|pair| endpoint_owner_key(&pair[0]) >= endpoint_owner_key(&pair[1]))
    {
        return Err(SenderAuthorityError::InvalidEndpointOwners);
    }
    normalize_endpoint_owners(endpoint_owners).map(|_| ())
}

fn endpoint_owner_key(owner: &EndpointOwner) -> (DeviceId, u32, IrohEndpointId) {
    (
        owner.selector.device_id,
        owner.selector.device_generation,
        owner.endpoint_id,
    )
}

fn normalize_endpoint_owners(
    endpoint_owners: &[EndpointOwner],
) -> Result<Vec<EndpointOwner>, SenderAuthorityError> {
    let mut owners = endpoint_owners.to_vec();
    owners.sort_by_key(endpoint_owner_key);
    owners.dedup();
    for (index, owner) in owners.iter().enumerate() {
        for other in &owners[index + 1..] {
            if owner.selector == other.selector && owner.endpoint_id != other.endpoint_id
                || owner.endpoint_id == other.endpoint_id && owner.selector != other.selector
            {
                return Err(SenderAuthorityError::InvalidEndpointOwners);
            }
        }
    }
    Ok(owners)
}

fn transport_snapshot_bytes(
    state: &TransportCasState,
    owners: &[EndpointOwner],
) -> Result<Vec<u8>, SenderAuthorityError> {
    let mut bytes = vec![1];
    match state {
        TransportCasState::Absent => bytes.push(0),
        TransportCasState::Selected(binding) => {
            bytes.push(1);
            let encoded = encode_canonical_body(binding.as_ref())
                .map_err(|_| SenderAuthorityError::Fingerprint)?;
            append_len(&mut bytes, encoded.len())?;
            bytes.extend_from_slice(&encoded);
        }
        TransportCasState::Conflicted {
            generation,
            competing_fingerprints,
        } => {
            bytes.push(2);
            bytes.extend_from_slice(&generation.to_le_bytes());
            append_len(&mut bytes, competing_fingerprints.len())?;
            for fingerprint in competing_fingerprints {
                bytes.extend_from_slice(fingerprint.as_bytes());
            }
        }
    }
    append_len(&mut bytes, owners.len())?;
    for owner in owners {
        bytes.extend_from_slice(owner.selector.device_id.as_bytes());
        bytes.extend_from_slice(&owner.selector.device_generation.to_le_bytes());
        bytes.extend_from_slice(owner.endpoint_id.as_bytes());
    }
    Ok(bytes)
}

fn append_len(bytes: &mut Vec<u8>, len: usize) -> Result<(), SenderAuthorityError> {
    let len = u32::try_from(len).map_err(|_| SenderAuthorityError::Fingerprint)?;
    bytes.extend_from_slice(&len.to_le_bytes());
    Ok(())
}

fn domain_fingerprint(domain: &str, bytes: &[u8]) -> [u8; 32] {
    blake3::derive_key(domain, bytes)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SenderAuthorityError {
    #[error("sender-authority bundle is invalid")]
    InvalidBundle,
    #[error("sender-authority subject does not match")]
    SubjectMismatch,
    #[error("sender account does not match derived or expected peer")]
    PeerAccountMismatch,
    #[error("sender-authority closure is missing")]
    MissingClosure,
    #[error("sender-authority closure is invalid")]
    InvalidClosure,
    #[error("sender-authority commitment does not match its closure")]
    CommitmentMismatch,
    #[error("persisted sender authority requires refresh")]
    RefreshRequired,
    #[error("sender authority rolls back persisted authority")]
    AuthorityRollback,
    #[error("sender authority forks persisted authority")]
    AuthorityFork,
    #[error("historical sender authority is not an ancestor")]
    HistoricalNotAncestor,
    #[error("historical manifest does not match subject")]
    HistoricalManifestMismatch,
    #[error("authority signer is not active")]
    InactiveSigner,
    #[error("historical packet author entry changed")]
    HistoricalAuthorChanged,
    #[error("sender-authority role signature is invalid")]
    InvalidRoleSignature,
    #[error("packet or receipt signature is invalid")]
    InvalidSubjectSignature,
    #[error("selected transport is invalid")]
    InvalidTransport,
    #[error("selected transport signature is invalid")]
    InvalidTransportSignature,
    #[error("selected transport selector or authenticated endpoint differs")]
    TransportSelectorMismatch,
    #[error("baseline transport differs from current manifest")]
    BaselineMismatch,
    #[error("selected transport is stale")]
    StaleTransport,
    #[error("selected transport conflict remains unresolved")]
    TransportConflict,
    #[error("selected endpoint has another owner")]
    EndpointConflict,
    #[error("persisted transport state is invalid")]
    InvalidTransportState,
    #[error("endpoint-owner state is inconsistent")]
    InvalidEndpointOwners,
    #[error("authority fingerprint encoding failed")]
    Fingerprint,
}
