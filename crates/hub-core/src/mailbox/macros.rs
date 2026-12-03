//! Body declarations reuse the sealed house codec; no alternate serialization.

mod signature_marker;
pub(crate) use signature_marker::require_final_signature;

macro_rules! mailbox_body {
    ($(#[$meta:meta])* $name:ident, max=$max:expr, ext=$ext:expr $(, ext_type=$ext_type:ty)?,
        { $($(#[$fm:meta])* $field:ident: $ty:ty),* $(,)? }
        $(; signature = $signature:ident)?
        $(; validate = $validate:expr)?
        $(; retain_unknown = $retention:literal)?
    ) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        pub struct $name {
            $($(#[$fm])* pub $field: $ty,)*
            /// Canonical extension fields, retained verbatim in signatures and rewrites.
            pub ext: $crate::mailbox::macros::extension_type!($($ext_type)?),
        }
        impl $name {
            /// Structural maximum including collection prefixes, full scalar
            /// widths and the reserved extension region. Aggregate caps may be smaller.
            ///
            /// bound: object -- the size of one item; nothing accumulates.
            pub const STRUCTURAL_MAX_BYTES: usize = $ext
                $(+ <$ty as $crate::mailbox::limits::WireMaximum>::MAX)*;
            /// Exact canonical signature preimage body: omit only this body's
            /// own signature, retaining complete children and extension bytes.
            /// Bodies without an own signature return their complete encoding.
            pub fn unsigned_bytes(&self) -> Result<Vec<u8>, $crate::codec::CanonicalWireError> {
                $crate::mailbox::macros::unsigned_body!(self; $($field),*; $($signature)?)
            }
        }
        impl $crate::codec::private::Sealed for $name {}
        impl $crate::codec::CanonicalBody for $name {
            const BODY_NAME: &'static str = stringify!($name);
            /// bound: object -- the size of one item; nothing accumulates.
            const MAX_BODY_BYTES: usize = $max;
            /// bound: object -- the size of one item; nothing accumulates.
            const MAX_EXTENSION_BYTES: usize = $ext;
            const RETAIN_UNKNOWN_IN_PARENT: bool = $crate::mailbox::macros::body_retention!($($retention)?);
            fn extensions(&self) -> Option<&dyn $crate::codec::ExtensionRegion> {
                Some(&self.ext)
            }
            fn validate_nested_regions(&self) -> Result<(), $crate::codec::CanonicalWireError> {
                $( $crate::codec::ValidateField::validate_field(&self.$field)?; )*
                Ok(())
            }
            $(fn validate_shape(&self) -> Result<(), $crate::codec::CanonicalShapeError> {
                ($validate)(self)
            })?
        }
    };
}
pub(crate) use mailbox_body;

macro_rules! extension_type {
    () => {
        $crate::codec::OpaqueExtensions
    };
    ($ext_type:ty) => {
        $ext_type
    };
}
pub(crate) use extension_type;

macro_rules! body_retention {
    () => {
        false
    };
    ($value:literal) => {
        $value
    };
}
pub(crate) use body_retention;

macro_rules! unsigned_body {
    ($value:expr; $($field:ident),*;) => {
        $crate::codec::encode_canonical_body($value)
    };
    ($value:expr; $($field:ident),+; $signature:ident) => {{
        $crate::mailbox::macros::require_final_signature!($signature; $($field),+);
        let signature: &$crate::wire::Ed25519Signature = &$value.$signature;
        let signature_size = postcard::experimental::serialized_size(signature)
            .map_err($crate::codec::CanonicalWireError::Encode)?;
        let mut core_size = 0_usize;
        $(
            core_size = core_size.checked_add(postcard::experimental::serialized_size(&$value.$field)
                .map_err($crate::codec::CanonicalWireError::Encode)?)
                .ok_or($crate::codec::CanonicalWireError::NonCanonical)?;
        )+
        let offset = core_size.checked_sub(signature_size)
            .ok_or($crate::codec::CanonicalWireError::NonCanonical)?;
        $crate::codec::without_signature($value, offset)
    }};
}
pub(crate) use unsigned_body;

#[cfg(test)]
mod tests;
