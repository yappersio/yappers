//! Local authority indexes and exact owner control state, all using canonical E64.

use crate::mailbox::{
    authority::AuthorityLocator,
    grants::GrantUpdate,
    ids::{GrantId, StoreId},
    mailbox_body,
    provisioning::RootSlotRoster,
    request::RequestBootstrap,
    sync_types::RetainedSecret,
};
use crate::{
    bounded::BoundedVec,
    codec::CanonicalBytes,
    ids::{AccountId, DeviceId},
};

mailbox_body! {
    /// Local mutation witness for complete recovery/publication source CAS, never policy precedence.
    ClientControlRevision,max=106,ext=64,{
        /// Owning account.
        account:AccountId,
        /// Monotonic local revision of mailbox control material included in publications.
        revision:u64,
    }
}
mailbox_body! {
    /// Trusted complete-governance metadata; wake paths read this and one revocation row.
    ClientAuthorityRow,max=6828,ext=64,{
        /// Local account owning the cache.
        account:AccountId,
        /// Account whose governance was verified.
        peer:AccountId,
        /// Commitment to exact sorted accepted governance bytes.
        fingerprint:[u8;32],
        /// Local compare-and-swap revision, never a publisher precedence rule.
        revision:u64,
        /// Number of retained accepted operations.
        operations:u32,
        /// Complete canonical operation storage charge.
        operation_bytes:u64,
        /// Future authority semantics freeze affected mutation paths.
        read_only:bool,
        /// Last house format level used for interpretation.
        format_level:u32,
        /// Exact projected manifest, absent when no active device remains.
        manifest:Option<CanonicalBytes<crate::manifest::DeviceManifest,5609>>,
        /// Accepted frontier including revocations when no active manifest remains.
        heads:BoundedVec<[u8;32],32>,
    }
}
mailbox_body! {
    /// Positive accepted revocation evidence; absence never proves revocation.
    ClientRevocationRow,max=165,ext=64,{
        /// Local cache owner.
        account:AccountId,
        /// Revoking account.
        peer:AccountId,
        /// Revoked device identity.
        device:DeviceId,
        /// Highest generation covered by accepted revocation.
        generation:u32,
    }
}
mailbox_body! {
    /// Current owner secrets and separately root-authenticated discovery material.
    ClientControlRow,max=3523,ext=64,ext_type=super::super::sync_types::AuthorityKeyGeneration,{
        /// Owning account.
        account:AccountId,
        /// Secret mailbox root material, never an account root signing seed.
        mrs:[u8;32],
        /// Secret that derived the retained current authority-access component.
        authority_mrs:[u8;32],
        /// Secret that derived the retained current request-key component.
        request_mrs:[u8;32],
        /// Current outer encryption epoch.
        epoch:u32,
        /// Monotonic authority-access content version.
        authority_epoch:u32,
        /// Explicit first-contact derivation epoch.
        request_epoch:u32,
        /// Publication bookkeeping, never global last-writer-wins authority.
        publisher_revision:u64,
        /// Exact owning account authority routes.
        own_authority:CanonicalBytes<AuthorityLocator,1419>,
        /// Exact root-signed request bootstrap.
        root_bootstrap:CanonicalBytes<RequestBootstrap,456>,
        /// Authority epoch signed into the selected request bootstrap access binding.
        bootstrap_authority_epoch:u32,
        /// Exact source locator matching that signed root bootstrap.
        request_authority:CanonicalBytes<AuthorityLocator,1419>,
        /// Highest components have a matching root access binding for new discovery.
        discovery_ready:bool,
    }
}
mailbox_body! {
    /// Per-store signed roster and last observed service reconciliation state.
    ClientStoreControlRow,max=11541,ext=64,{
        /// Owning account.
        account:AccountId,
        /// Stable service identity.
        store:StoreId,
        /// Exact root-signed current roster.
        roster:CanonicalBytes<RootSlotRoster,11368>,
        /// Last authenticated service incarnation; zero before first Auth.
        incarnation:[u8;16],
        /// Highest observed authenticated service control floor.
        control_revision:u64,
        /// Whether this store reported its control image ready.
        ready:bool,
        /// Last exact service grant digest.
        grant_digest:[u8;32],
    }
}
mailbox_body! {
    /// Private owner-side grant binding for current or retained encrypted copies.
    ClientGrantOwnerRow,max=386,ext=64,{
        /// Owning account.
        account:AccountId,
        /// Store containing this allocation-bound grant.
        store:StoreId,
        /// Exact grant identity.
        grant:GrantId,
        /// Private contact association, never sent to the mailbox service.
        peer:AccountId,
        /// MRS epoch that derived this grant binding.
        epoch:u32,
        /// Exact complete grant decision, including retired/unknown policy bytes.
        decision:CanonicalBytes<GrantUpdate,219>,
    }
}
mailbox_body! {
    /// Prior secret retained until every frozen dependent copy reaches its deadline.
    ClientRetainedSecretRow,max=208,ext=64,{
        /// Owning account.
        account:AccountId,
        /// Exact bounded retained-secret metadata.
        secret:CanonicalBytes<RetainedSecret,111>,
    }
}

mailbox_body! {
    /// One original coherent root binding, retained separately from independently converged current components.
    ClientDiscoverySourceRow,max=2049,ext=64,ext_type=super::super::sync_types::AuthorityKeyGeneration,{
        /// Owning account.
        account:AccountId,
        /// Original authority-access content version.
        authority_epoch:u32,
        /// Original request derivation epoch.
        request_epoch:u32,
        /// Original authority component's mailbox secret.
        authority_mrs:[u8;32],
        /// Original request component's mailbox secret.
        request_mrs:[u8;32],
        /// Exact source locator whose access hash the bootstrap authenticated.
        authority:CanonicalBytes<AuthorityLocator,1419>,
        /// Exact original root-signed bootstrap, never synthesized from mixed components.
        bootstrap:CanonicalBytes<RequestBootstrap,456>,
    }
}
mailbox_body! {
    /// Previously installed root-authenticated request epoch, retained for already accepted copies.
    ClientRequestKeyRow,max=591,ext=64,{
        /// Owning account.
        account:AccountId,
        /// Original mailbox secret deriving this request namespace.
        mrs:[u8;32],
        /// Exact independently rotated request epoch.
        epoch:u32,
        /// Original root-signed keys and entries, never synthesized during convergence.
        bootstrap:CanonicalBytes<RequestBootstrap,456>,
    }
}
mailbox_body! {
    /// Bounded control pool accounting, committed with its exact row changes.
    ClientControlUsage,max=79,ext=64,{
        /// Number of charged structured/control rows.
        rows:u32,
        /// Exact key and encoded value bytes.
        bytes:u64,
    }
}

mailbox_body! {
    /// Per-store exact grant-ledger counts; decisions remain one row per identity.
    ClientGrantCounts,max=122,ext=64,{
        /// Local owner account.
        account:AccountId,
        /// Stable service namespace.
        store:StoreId,
        /// Understood active decisions.
        active:u32,
        /// Revoked and opaque retained decisions.
        retired:u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::CanonicalBody;
    #[test]
    fn full_extension_structural_maxima_are_exact() {
        assert_eq!(
            ClientControlRevision::STRUCTURAL_MAX_BYTES,
            ClientControlRevision::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientAuthorityRow::STRUCTURAL_MAX_BYTES,
            ClientAuthorityRow::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientRevocationRow::STRUCTURAL_MAX_BYTES,
            ClientRevocationRow::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientControlRow::STRUCTURAL_MAX_BYTES,
            ClientControlRow::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientStoreControlRow::STRUCTURAL_MAX_BYTES,
            ClientStoreControlRow::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientGrantOwnerRow::STRUCTURAL_MAX_BYTES,
            ClientGrantOwnerRow::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientRetainedSecretRow::STRUCTURAL_MAX_BYTES,
            ClientRetainedSecretRow::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientRequestKeyRow::STRUCTURAL_MAX_BYTES,
            ClientRequestKeyRow::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientDiscoverySourceRow::STRUCTURAL_MAX_BYTES,
            ClientDiscoverySourceRow::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientControlUsage::STRUCTURAL_MAX_BYTES,
            ClientControlUsage::MAX_BODY_BYTES
        );
        assert_eq!(
            ClientGrantCounts::STRUCTURAL_MAX_BYTES,
            ClientGrantCounts::MAX_BODY_BYTES
        );
    }
}

#[cfg(test)]
pub(super) mod forward_tests;

mailbox_body! {
    /// Creation-owned permission to initialize once; completion never reopens after local state loss.
    ClientInitialSetup,max=166,ext=64,{
        /// Fresh account whose identity journal created this permission.
        account:AccountId,
        /// Original device holding the authorized initial slot keys.
        device:DeviceId,
        /// Original device generation.
        generation:u32,
        /// Exact genesis authorization, not a shape inferred on ordinary startup.
        authorization:[u8;32],
        /// A verified owner image permanently consumes this permission.
        completed:bool,
    }
}
