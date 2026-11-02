//! Signup admission binds the configured service and seed-derived recovery identity.
//! Only understood signed inputs enter fresh control composition; no secret is retained here.
use super::InitialSetupError;
use hub_core::{
    codec::{CanonicalBody, CanonicalBytes},
    mailbox::{
        provisioning::AllocationCertificate,
        service::{Descriptor, StoreIntroduction},
    },
};
use hub_crypto::{
    RootVaultSession,
    mailbox::{PersistentDomain, verify_persistent},
};
use hub_net::mailbox_probe::{StorePin, VerifiedStoreRoute};

/// Verified signup inputs, not a claim that a roster, ledger or record was installed remotely.
pub struct InitialStore {
    /// Explicit configured service authority; carried data never adds trust.
    pub(in crate::mailbox) pin: StorePin,
    /// Complete service-signed allocation admission, including retained even fields.
    pub(in crate::mailbox) certificate:
        CanonicalBytes<AllocationCertificate, { AllocationCertificate::MAX_BODY_BYTES }>,
    /// Complete verified descriptor, retained for pending later-store enrollment.
    pub(in crate::mailbox) descriptor: CanonicalBytes<Descriptor, { Descriptor::MAX_BODY_BYTES }>,
    /// Current service-signed routing introduction, with original canonical fields retained.
    pub(in crate::mailbox) introduction:
        CanonicalBytes<StoreIntroduction, { StoreIntroduction::MAX_BODY_BYTES }>,
}
impl InitialStore {
    pub(in crate::mailbox) fn from_pending(
        root: &RootVaultSession,
        pin: StorePin,
        pending: &hub_core::mailbox::storage_types::client_enrollment::ClientPendingEnrollment,
        now_ms: u64,
    ) -> Result<Self, InitialSetupError> {
        let route = hub_net::mailbox_probe::verify_description(
            pin,
            &hub_core::mailbox::replies::DescribeReply {
                descriptor: pending.descriptor.clone(),
                introduction: pending.introduction.clone(),
                certificate: Some(pending.certificate.clone()),
                server_time_ms: None,
                ext: Default::default(),
            },
            now_ms,
        )?;
        Self::verified(root, &route, pending.certificate.clone(), now_ms)
    }

    /// Verifies allocation signature, exact seed-derived binding and current pinned introduction.
    pub fn verified(
        root: &RootVaultSession,
        route: &VerifiedStoreRoute,
        certificate: CanonicalBytes<
            AllocationCertificate,
            { AllocationCertificate::MAX_BODY_BYTES },
        >,
        now_ms: u64,
    ) -> Result<Self, InitialSetupError> {
        let pin = route.pin();
        let value = certificate.decode()?;
        let derived = root.mailbox_root(pin.store_id())?;
        let intro = route.introduction();
        if value.store_id != pin.store_id()
            || value.allocation != derived.allocation()
            || value.recovery_key != derived.recovery_signing().public_key().into_bytes()
            || value.recovery_encryption_key
                != derived.recovery_encryption().public_key().into_bytes()
            || intro.store_id != pin.store_id()
            || intro.service_key != pin.service_key().into_bytes()
            || intro.expires_at <= now_ms
        {
            return Err(InitialSetupError::Binding);
        }
        verify_persistent(
            pin.service_key(),
            PersistentDomain::Allocation,
            &[],
            &value.unsigned_bytes()?,
            value.signature,
        )?;
        verify_persistent(
            pin.service_key(),
            PersistentDomain::StoreIntroduction,
            &[],
            &intro.unsigned_bytes()?,
            intro.signature,
        )?;
        Ok(Self {
            pin,
            certificate,
            descriptor: CanonicalBytes::from_value(route.descriptor())?,
            introduction: CanonicalBytes::from_value(intro)?,
        })
    }
}
