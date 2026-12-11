//! Exact control ownership and accounting rows for the synchronous mailbox store.
//!
//! These internal bodies preserve canonical grant bytes and epoch ownership;
//! decoding never authorizes a caller or changes any durable state (I04, I30).

use super::super::{grants::GrantUpdate, ids::AllocationId, mailbox_body};
use crate::codec::CanonicalBytes;

crate::codec::extensions! {
    /// Local service admission witness; not a sender-supplied grant permission.
    pub struct GrantAdmissionExtensions {
        /// Accepted roster revision at the grant's last installation.
        60 => roster_revision: u64,
    }
}
crate::codec::extensions! {
    /// The allocation's grant accounting fields.
    pub struct ControlUsageExtensions {
        /// The allocation's grant revision floor (`grants::GrantLedgerExtensions`): the highest
        /// revision of a revoked contact decision this store applied and dropped.
        2 => grant_floor: u32,
        /// The last finished grant-set digest, kept while `digest` is absent and its rebuild
        /// waits, so `Auth` still answers (MBX-11).
        3 => settled_digest: [u8; 32],
    }
}
mailbox_body! {
    /// One latest live grant decision, scoped to its owner.
    StoredGrant, max=322, ext=64, ext_type=GrantAdmissionExtensions, {
        /// Allocation owning this grant namespace entry.
        allocation: AllocationId,
        /// Exact complete canonical policy, including all retained extensions.
        update: CanonicalBytes<GrantUpdate, 219>,
        /// Allocation epoch at publication; earlier epochs grant no current rights.
        epoch: u32,
    }
}

mailbox_body! {
    /// Actual current control counts and encoded byte charges, separate from inbox usage.
    ControlUsage, max=132, ext=64, ext_type=ControlUsageExtensions, {
        /// Number of active ordinary and authority-read entries.
        active: u32,
        /// Number of retained opaque decisions; no understood revoked decision stays.
        retired: u32,
        /// Charged encoded rows and bounded index keys, in bytes.
        bytes: u64,
        /// Total u32BE length prefixes plus exact latest GrantUpdate bytes.
        digest_bytes: u32,
        /// Monotonic cache generation; any changed decision invalidates old work.
        digest_generation: u64,
        /// Exact sorted grant-set digest, absent while bounded maintenance runs.
        digest: Option<[u8; 32]>,
    }
}

mailbox_body! {
    /// Bounded UTC bucket counter used for authenticated control and signup rates.
    ControlCounter, max=79, ext=64, {
        /// Aligned UTC day or minute bucket, determined by the owning table key.
        bucket: u64,
        /// Number of admitted operations in this bucket.
        count: u32,
    }
}

mailbox_body! {
    /// Latest explicit stale-image restore, retained as operator audit metadata.
    RestoreMarker, max=106, ext=64, {
        /// Message incarnation before the acknowledged restore.
        old_incarnation: [u8; 16],
        /// Fresh message incarnation durably installed by the restore.
        new_incarnation: [u8; 16],
        /// Effective store time when the restored image was opened.
        restored_at_ms: u64,
    }
}

mailbox_body! {
    /// Latest explicit operator correction of the durable clock floor.
    ClockCorrection, max=84, ext=64, {
        /// Effective clock floor before the operator's correction.
        old_floor_ms: u64,
        /// Independently verified wall-clock sample chosen by the operator.
        new_floor_ms: u64,
    }
}
