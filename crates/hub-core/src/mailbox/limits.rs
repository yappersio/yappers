//! Structural Postcard maxima, including every CB boundary and extension budget.

use super::ids::*;
use crate::codec::{CanonicalBytes, Code};
use crate::{
    bounded::{BoundedBytes, BoundedVec},
    wire::Ed25519Signature,
};

/// Maximum bytes for one canonical field; open scalars reserve their full width.
pub(crate) trait WireMaximum {
    const MAX: usize;
}

/// Canonical varint width of a bounded collection's largest length prefix.
pub(crate) const fn prefix(mut value: usize) -> usize {
    let mut bytes = 1;
    while value >= 128 {
        bytes += 1;
        value >>= 7;
    }
    bytes
}
impl<const N: usize> WireMaximum for BoundedBytes<N> {
    /// bound: object -- the encoded size of one value of this type; nothing accumulates.
    const MAX: usize = prefix(N) + N;
}
impl<T, const N: usize> WireMaximum for CanonicalBytes<T, N> {
    /// bound: object -- the encoded size of one value of this type; nothing accumulates.
    const MAX: usize = prefix(N) + N;
}
impl<T: WireMaximum, const N: usize> WireMaximum for BoundedVec<T, N> {
    /// bound: object -- the encoded size of one value of this type; nothing accumulates.
    const MAX: usize = prefix(N) + N * T::MAX;
}
impl<T: WireMaximum> WireMaximum for Option<T> {
    /// bound: object -- the encoded size of one value of this type; nothing accumulates.
    const MAX: usize = 1 + T::MAX;
}
impl<A: WireMaximum, B: WireMaximum> WireMaximum for (A, B) {
    /// bound: object -- the encoded size of one value of this type; nothing accumulates.
    const MAX: usize = A::MAX + B::MAX;
}
impl<const N: usize> WireMaximum for [u8; N] {
    /// bound: object -- the encoded size of one value of this type; nothing accumulates.
    const MAX: usize = N;
}
macro_rules! widths {
    ($($ty:ty => $width:expr),* $(,)?) => { $(impl WireMaximum for $ty { const MAX: usize = $width; })* };
}
widths!(u8=>1, bool=>1, u16=>3, u32=>5, u64=>10, Code=>3,
    Ed25519Signature=>64, StoreId=>16, SlotId=>16, GrantId=>16,
    CopyId=>32, AllocationId=>32, crate::ids::AccountId=>32,
    crate::ids::DeviceId=>32, crate::ids::DeliveryId=>16, crate::ids::PacketId=>32);

widths!(
    super::copy::Wake => 3, super::copy::SizeClass => 3, super::copy::InnerKind => 3,
    super::bootstrap::SlotProposalPurpose => 3, super::request::ControlKind => 3,
    super::work::WorkPurpose => 3, super::work::AdmissionKind => 3,
    super::grants::GrantKind => 3, super::grants::GrantState => 3,
    super::records::RecordKind => 3, super::records::RecoveryContactState => 3,
    super::records::RecoveryEnabled => 3,
    super::receipt::ReceiptState => 3,
);

widths!(super::storage_types::slots::SlotState => 3, super::storage_types::slots::AllocationState => 3);

widths!(super::ops::FrameKind=>3,super::requests::AuthRole=>3,super::inbox::AckDisposition=>3,super::inbox::GrantResultState=>3,super::error::ErrorCode=>3,super::replies::AuthState=>3,super::replies::ControlState=>3,super::replies::PutState=>3,super::replies::StatusState=>3,super::replies::GetState=>3,super::replies::PushState=>3);
