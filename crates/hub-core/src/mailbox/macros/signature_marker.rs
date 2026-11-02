//! Compile-time proof that an explicitly selected signature is the final core field.

macro_rules! require_final_signature {
    ($signature:ident; $last:ident) => {
        macro_rules! check_signature_marker {
            ($signature) => {};
            ($_other:ident) => {
                compile_error!("signature marker must name the final core field");
            };
        }
        check_signature_marker!($last);
    };
    ($signature:ident; $_head:ident, $($tail:ident),+) => {
        $crate::mailbox::macros::require_final_signature!($signature; $($tail),+);
    };
}
pub(crate) use require_final_signature;
