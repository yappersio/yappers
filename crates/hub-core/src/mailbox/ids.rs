//! Primitive mailbox identities have fixed widths; codes remain open (I34).

macro_rules! identifier {
    ($(#[$meta:meta])* $name:ident, $width:expr) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash,
            serde::Serialize, serde::Deserialize)]
        #[serde(transparent)]
        pub struct $name([u8; $width]);
        impl $name {
            /// Wraps bytes produced by the identity's specified derivation.
            pub const fn from_bytes(bytes: [u8; $width]) -> Self { Self(bytes) }
            /// Borrows the fixed canonical representation.
            pub const fn as_bytes(&self) -> &[u8; $width] { &self.0 }
            /// Returns the fixed canonical representation.
            pub const fn into_bytes(self) -> [u8; $width] { self.0 }
            /// Whether all bytes are zero; meaning depends on the operation.
            pub fn is_zero(&self) -> bool { self.0.iter().all(|byte| *byte == 0) }
        }
        impl AsRef<[u8]> for $name {
            fn as_ref(&self) -> &[u8] { &self.0 }
        }
        impl crate::codec::ValidateField for $name {}
    };
}

identifier!(/// Stable service identity, pinned independently of its endpoint.
    StoreId, 16);
identifier!(/// Per-store seed-derived allocation identity.
    AllocationId, 32);
identifier!(/// Store-bound hash of a device slot public key.
    SlotId, 16);
identifier!(/// Contact grant identity; zero denotes authenticated own-history only.
    GrantId, 16);
identifier!(/// Keyed identity of an immutable logical artifact revision.
    CopyId, 32);
