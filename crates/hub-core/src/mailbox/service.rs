//! Service-signed discovery with separate endpoint and service identities (I16).

use super::ids::StoreId;
use super::mailbox_body;
use super::provisioning::Plan;
use crate::codec::CanonicalBytes;
use crate::{
    bounded::{BoundedBytes, BoundedVec},
    wire::Ed25519Signature,
};

/// Descriptor hint for existing R5 push support; never an authority grant.
pub const OPTIONAL_PUSH: u32 = 1;
/// Descriptor hint for purpose-bound admission work support.
pub const OPTIONAL_WORK: u32 = 2;

mailbox_body! {
    /// Daily service-signed endpoint and supported plan ceiling.
    Descriptor, max=2422, ext=64, {
        /// Stable identity pinned by the catalog.
        store_id: StoreId,
        /// Transport endpoint, independently replaceable from service identity.
        endpoint: [u8; 32],
        /// Previously pinned service signature verification key.
        service_key: [u8; 32],
        /// Service region label, at most 32 bytes.
        region: BoundedBytes<32>,
        /// Untrusted relay hints; privacy mode still filters by configured trust.
        relays: BoundedVec<BoundedBytes<512>, 4>,
        /// Descriptor creation in Unix milliseconds.
        issued_at: u64,
        /// Descriptor expiry in Unix milliseconds; lifetime is 24 hours.
        expires_at: u64,
        /// Optional positive feature hints; unknown bits grant no rights.
        optional_flags: u32,
        /// Supported operating ceiling, not reserved storage.
        plan: CanonicalBytes<Plan, 98>,
        /// Signature under hub.mailbox.descriptor.v1.
        signature: Ed25519Signature,
    }; signature = signature
}
mailbox_body! {
    /// Bundled service trust pin; contact-provided hints cannot add one.
    CatalogEntry, max=2362, ext=64, {
        /// Service verification key pinned by the installed catalog.
        service_key: [u8; 32],
        /// Stable mailbox service identity.
        store_id: StoreId,
        /// Configured candidate transport endpoint identities.
        endpoints: BoundedVec<[u8; 32], 4>,
        /// Explicitly trusted configured relay entries.
        trusted_relays: BoundedVec<BoundedBytes<512>, 4>,
        /// Complete unsigned catalog signature under hub.mailbox.catalog.v1.
        signature: Ed25519Signature,
    }; signature = signature
}
mailbox_body! {
    /// Compact signed route produced alongside every Describe response.
    StoreIntroduction, max=476, ext=64, {
        /// Stable service identity covered by enclosing authority evidence.
        store_id: StoreId,
        /// Signed transport endpoint.
        endpoint: [u8; 32],
        /// Already-pinned service verification key.
        service_key: [u8; 32],
        /// Routing hint that never expands relay trust.
        relay_hint: BoundedBytes<256>,
        /// Expiry in Unix milliseconds; expired routes only refresh Describe.
        expires_at: u64,
        /// Signature under hub.mailbox.store-introduction.v1.
        signature: Ed25519Signature,
    }; signature = signature
}
