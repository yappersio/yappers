//! Fixed-width protocol identifiers.
//!
//! Construction accepts already generated or derived bytes. The component that
//! owns an identifier's derivation class remains responsible for producing
//! those bytes according to ADR 0001.

use serde::{Deserialize, Serialize};

macro_rules! fixed_id {
    ($(#[$meta:meta])* $name:ident, $len:expr) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name([u8; $len]);

        impl $name {
            /// Width of this identifier on the V1 wire.
            pub const BYTE_LEN: usize = $len;

            /// Wraps bytes produced by the identifier's owning derivation.
            #[must_use]
            pub const fn from_bytes(bytes: [u8; $len]) -> Self {
                Self(bytes)
            }

            /// Borrows the exact wire bytes without exposing mutable access.
            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; $len] {
                &self.0
            }

            /// Returns the exact wire bytes.
            #[must_use]
            pub const fn into_bytes(self) -> [u8; $len] {
                self.0
            }
        }

        impl AsRef<[u8]> for $name {
            fn as_ref(&self) -> &[u8] {
                &self.0
            }
        }
    };
}

fixed_id!(
    /// Account identity: raw root Ed25519 public-key bytes.
    AccountId,
    32
);
fixed_id!(
    /// Stable random device identity, independent of device generations.
    DeviceId,
    32
);
fixed_id!(
    /// Raw Iroh endpoint identity bytes.
    IrohEndpointId,
    32
);
fixed_id!(
    /// Domain-separated hash of a device manifest body.
    ManifestId,
    32
);
fixed_id!(
    /// Domain-separated hash of a device encryption public key.
    EncryptionKeyId,
    32
);
fixed_id!(
    /// Domain-separated account-document identity.
    DocumentId,
    32
);
fixed_id!(
    /// Domain-separated synchronization and authorization scope identity.
    ScopeId,
    32
);
fixed_id!(
    /// Domain-separated identity of one encrypted packet revision.
    PacketId,
    32
);
fixed_id!(
    /// Domain-separated identity of one device source-chain operation.
    OperationId,
    32
);
fixed_id!(
    /// Domain-separated identity of one root-governance operation.
    GovernanceOpId,
    32
);
fixed_id!(
    /// Domain-separated identity of one peer-scoped relationship event.
    RelationshipEventId,
    32
);
fixed_id!(
    /// Domain-separated identity of one relationship freeze-opening record.
    RelationshipFreezeEvidenceId,
    32
);
fixed_id!(
    /// Domain-separated hash of one peer-governance evidence set.
    PeerGovernanceEvidenceSetHashV1,
    32
);
fixed_id!(
    /// Domain-separated digest of one peer-governance envelope.
    PeerGovernanceEnvelopeDigestV1,
    32
);
fixed_id!(
    /// Domain-separated identity of one deterministic account view.
    AccountViewId,
    32
);
fixed_id!(
    /// Domain-separated identity of one deterministic V2 account view.
    AccountViewIdV2,
    32
);
fixed_id!(
    /// Domain-separated public identity of a capability secret.
    CapabilityId,
    32
);
fixed_id!(
    /// Random mailbox inbox identity.
    MailboxInboxId,
    32
);
fixed_id!(
    /// Stable logical-delivery identity shared by encrypted revisions.
    DeliveryId,
    16
);
fixed_id!(
    /// Random identity of one friendship request.
    FriendRequestId,
    16
);
fixed_id!(
    /// Random identity of one pairing session.
    PairingSessionId,
    16
);
fixed_id!(
    /// Random correlation identity of one mailbox command stream.
    MailboxRequestId,
    16
);
fixed_id!(
    /// Random identity of one bounded mailbox fetch lease.
    MailboxLeaseId,
    16
);
fixed_id!(
    /// Domain-separated identity of one queued mailbox item.
    MailboxItemId,
    32
);
fixed_id!(
    /// Domain-separated identity of one signed V2 catalog request.
    CatalogRequestIdV2,
    32
);
fixed_id!(
    /// Domain-separated identity of one complete V2 device catalog snapshot.
    CatalogIdV2,
    32
);
fixed_id!(
    /// Domain-separated identity of one signed V2 catalog page.
    CatalogPageIdV2,
    32
);
fixed_id!(
    /// Domain-separated identity of one signed V2 peer-governance request.
    PeerGovernanceRequestIdV2,
    32
);
fixed_id!(
    /// Domain-separated identity of one complete V2 peer-governance closure.
    PeerGovernanceClosureIdV2,
    32
);
fixed_id!(
    /// Domain-separated identity of one signed V2 peer-governance page.
    PeerGovernancePageIdV2,
    32
);
