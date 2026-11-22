//! Fresh-account control composition follows verified signup and precedes the first Allocate.
//! It performs no I/O or install, keeps root derivation inside its unlocked session, and is not Reset.
use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalBytes, CanonicalWireError, decode_canonical_body},
    governance::DeviceAuthorizedPayload,
    mailbox::{
        bootstrap::SlotProposalBatch, storage_types::client_enrollment::ClientPendingEnrollment,
        sync_types::MailboxSyncState, ticket::DeviceCertificate,
    },
    wire::{Ed25519Signature, GovernanceActionKind},
};
use hub_crypto::{DeviceKeyBundle, EntropySource, RootVaultSession, mailbox::MailboxSecret};
use hub_viewbase::ValidatedMailboxAuthority;
mod admitted;
pub use admitted::InitialStore;
mod signup;
pub use signup::{SignupTurn, signup_on_session};
mod initialize;
pub use initialize::initialize;
pub(in crate::mailbox) use initialize::{admit, initialize_current};

/// Fresh setup failures preserve all existing local and remote control state.
#[derive(Debug, thiserror::Error)]
pub enum InitialSetupError {
    /// Verified fresh state lost its original durable identity/governance compare-and-set.
    #[error(transparent)]
    Repository(#[from] Box<hub_store::mailbox::MailboxError>),
    /// The original shared account admission or bounded signup RPC failed.
    #[error(transparent)]
    Fetch(#[from] Box<crate::mailbox::fetch::FetchError>),
    /// The service's signed description did not match the configured identity or endpoint.
    #[error(transparent)]
    Description(#[from] Box<hub_net::mailbox_probe::DescriptionError>),
    /// Signed canonical input is malformed or requires future semantics.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// Signature, root derivation or slot-key derivation failed.
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    /// Fresh random MRS material was unavailable.
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    /// An existing protocol vector bound was exceeded.
    #[error(transparent)]
    Bound(#[from] hub_core::bounded::LimitError),
    /// MS-4: the work a store asked of the signup could not be solved on this device.
    #[error(transparent)]
    Work(#[from] hub_crypto::WorkError),
    /// The work solver gave up without a solution.
    #[error("the work a mailbox asked of the signup was not solved")]
    WorkUnsolved,
    /// Input is not one fresh root device or one/two distinct admitted stores.
    #[error("fresh mailbox setup does not match its root, device or selected stores")]
    Binding,
}
impl From<hub_store::mailbox::MailboxError> for InitialSetupError {
    fn from(error: hub_store::mailbox::MailboxError) -> Self {
        Self::Repository(Box::new(error))
    }
}
impl From<crate::mailbox::fetch::FetchError> for InitialSetupError {
    fn from(error: crate::mailbox::fetch::FetchError) -> Self {
        Self::Fetch(Box::new(error))
    }
}
impl From<hub_net::mailbox_probe::DescriptionError> for InitialSetupError {
    fn from(error: hub_net::mailbox_probe::DescriptionError) -> Self {
        Self::Description(Box::new(error))
    }
}

/// Signs one initial control image with a fresh random MRS and the actual local slot keys.
/// Caller installs it atomically through the existing verified repository before any Allocate.
/// Existing accounts requiring recovery or Reset must use those separate authority owners.
pub fn compose_initial_state(
    root: &RootVaultSession,
    device: &DeviceKeyBundle,
    authority: &ValidatedMailboxAuthority,
    stores: &[InitialStore],
    proposals: &[SlotProposalBatch],
    entropy: &mut impl EntropySource,
) -> Result<MailboxSyncState, InitialSetupError> {
    let account = root.root().account_id();
    let manifest = authority
        .manifest()
        .map_err(|_| InitialSetupError::Binding)?;
    if authority.account() != account || !(1..=2).contains(&stores.len()) || proposals.len() > 96 {
        return Err(InitialSetupError::Binding);
    }
    let author = authority
        .operations()
        .iter()
        .find(|op| {
            op.unsigned.id_body.action_kind == GovernanceActionKind::AUTHORIZE
                && decode_canonical_body::<DeviceAuthorizedPayload>(
                    op.unsigned.id_body.action_payload.as_slice(),
                )
                .is_ok_and(|p| {
                    p.device_id == device.device_id() && p.device_generation == device.generation()
                })
        })
        .ok_or(InitialSetupError::Binding)?;
    if !manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == device.device_id() && entry.device_generation == device.generation()
        })
    {
        return Err(InitialSetupError::Binding);
    }
    let authorized: DeviceAuthorizedPayload =
        decode_canonical_body(author.unsigned.id_body.action_payload.as_slice())?;
    if authorized.device_id != device.device_id()
        || authorized.device_generation != device.generation()
        || authorized.signing_public_key != device.signing_key().public_key()
        || authorized.encryption_public_key != device.encryption_key().public_key()
    {
        return Err(InitialSetupError::Binding);
    }
    let certificate = root
        .root()
        .sign_mailbox_device_certificate(DeviceCertificate {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_key: device.signing_key().public_key().into_bytes(),
            encryption_key: device.encryption_key().public_key().into_bytes(),
            pending: false,
            authorization_id: author.unsigned.governance_op_id.into_bytes(),
            root_signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        })?;
    let mut selected = stores.iter().collect::<Vec<_>>();
    selected.sort_by_key(|store| store.pin.store_id());
    if selected.windows(2).any(|pair| match pair {
        [a, b] => a.pin.store_id() == b.pin.store_id(),
        _ => false,
    }) {
        return Err(InitialSetupError::Binding);
    }
    let mut mrs = [0; 32];
    entropy.fill(&mut mrs)?;
    let secret = MailboxSecret::from_bytes(mrs.into());
    let (mut rosters, mut sources) = (Vec::new(), Vec::new());
    for store in selected {
        let pending = ClientPendingEnrollment {
            account,
            store: store.pin.store_id(),
            certificate: store.certificate.clone(),
            descriptor: store.descriptor.clone(),
            introduction: store.introduction.clone(),
            missing: BoundedVec::new(Vec::new())?,
            ext: Default::default(),
        };
        let own = device
            .mailbox_enrollment_signer()
            .propose(account, &store.certificate.decode()?)?;
        let mut batches = proposals
            .iter()
            .filter(|batch| {
                batch.context == own.context
                    && (batch.device != own.device || batch.generation != own.generation)
            })
            .cloned()
            .collect::<Vec<_>>();
        batches.push(own);
        let slots = super::enrollment::complete::validated_slots(manifest, &pending, &batches)?
            .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?;
        let roster = super::enrollment::complete::approve_roster(
            root,
            store.pin.service_key(),
            1,
            &pending,
            None,
            slots,
        )?;
        rosters.push(CanonicalBytes::from_value(&roster)?);
        sources.push(super::discovery_binding::DiscoverySource {
            introduction: store.introduction.clone(),
            ext: Default::default(),
        });
    }
    let discovery = super::discovery_binding::compose(
        &secret,
        &secret,
        1,
        1,
        1,
        &rosters,
        sources,
        Vec::new(),
    )?;
    let bootstrap = root
        .root()
        .sign_mailbox_request_bootstrap(discovery.bootstrap)?;
    Ok(MailboxSyncState {
        account,
        publisher_revision: 1,
        mrs,
        epoch: 1,
        authority_epoch: 1,
        request_epoch: 1,
        retained: BoundedVec::new(Vec::new())?,
        rosters: BoundedVec::new(rosters)?,
        certificates: BoundedVec::new(vec![CanonicalBytes::from_value(&certificate)?])?,
        grants: discovery.grants,
        received: BoundedVec::new(Vec::new())?,
        own_authority: CanonicalBytes::from_value(&discovery.authority)?,
        root_bootstrap: CanonicalBytes::from_value(&bootstrap)?,
        ext: Default::default(),
    })
}
