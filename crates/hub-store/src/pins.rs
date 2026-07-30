//! Durable ownership, quota, and operation leases for encrypted content.

use std::fmt;

use hub_core::{
    content::CONTENT_MAX_CIPHERTEXT_BYTES,
    ids::{CiphertextBlobHash, ContentId},
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};
use serde::{Deserialize, Serialize};

use crate::{
    PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind, PhysicalBlobStoreError, Store,
    StoreError, schema,
};

const PIN_VALUE_VERSION: u16 = 1;
const LEASE_VALUE_VERSION: u16 = 1;
const CLAIM_VALUE_VERSION: u16 = 1;
const QUARANTINE_VALUE_VERSION: u16 = 1;
const CHECKSUM_BYTES: usize = 32;
const PIN_CHECKSUM_CONTEXT: &str = "hub.content-pin-store.v1";
const LEASE_CHECKSUM_CONTEXT: &str = "hub.content-lease-store.v1";
const CLAIM_CHECKSUM_CONTEXT: &str = "hub.content-gc-claim-store.v1";
const QUARANTINE_CHECKSUM_CONTEXT: &str = "hub.content-quarantine-store.v1";
const MAX_PIN_RECORD_BYTES: usize = 16 * 1024;
const MAX_LEASE_RECORD_BYTES: usize = 512;
const MAX_CLAIM_RECORD_BYTES: usize = 512;
const MAX_QUARANTINE_RECORD_BYTES: usize = 256;
const MAX_CONTENT_PIN_METADATA_BYTES_TOTAL: usize = 64 * 1024 * 1024;

pub const MAX_CONTENT_PIN_RECORDS: usize = 10_000;
pub const CONTENT_QUARANTINE_RECORD_RESERVE: usize = 256;
pub const MAX_CONTENT_PIN_RECORDS_TOTAL: usize =
    MAX_CONTENT_PIN_RECORDS + CONTENT_QUARANTINE_RECORD_RESERVE;
pub const MAX_CONTENT_PIN_REFERENCES: usize = 32;
pub const MAX_CONTENT_LEASES_PER_CONTENT: usize = 64;
pub const MAX_CONTENT_LEASE_RECORDS: usize = 100_000;
pub const MAX_CONTENT_CIPHERTEXT_BYTES_TOTAL: u64 = 16 * 1024 * 1024 * 1024;
pub const MAX_CONTENT_QUARANTINE_CIPHERTEXT_BYTES_TOTAL: u64 =
    CONTENT_MAX_CIPHERTEXT_BYTES * CONTENT_QUARANTINE_RECORD_RESERVE as u64;
pub const CONTENT_GC_GRACE_MS: u64 = 24 * 60 * 60 * 1_000;
pub const MAX_CONTENT_LEASE_TTL_MS: u64 = 5 * 60 * 1_000;

macro_rules! local_id {
    ($name:ident) => {
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name([u8; 16]);

        impl $name {
            #[must_use]
            pub const fn from_bytes(bytes: [u8; 16]) -> Self {
                Self(bytes)
            }

            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; 16] {
                &self.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(concat!(stringify!($name), "([REDACTED])"))
            }
        }
    };
}

local_id!(ContentPinOwnerId);
local_id!(ContentLeaseToken);
local_id!(ContentGcClaimToken);

fn lease_expiry(lease_now_ms: u64, lease_ttl_ms: u64) -> Result<u64, ContentPinStoreError> {
    if lease_ttl_ms == 0 || lease_ttl_ms > MAX_CONTENT_LEASE_TTL_MS {
        return Err(ContentPinStoreError::InvalidLease);
    }
    lease_now_ms
        .checked_add(lease_ttl_ms)
        .ok_or(ContentPinStoreError::TimeOverflow)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentPinReason {
    OutgoingTransfer,
    ReceivedCopy,
    User,
    Reseed,
    RoomHistory,
}

impl ContentPinReason {
    const fn code(self) -> u8 {
        match self {
            Self::OutgoingTransfer => 1,
            Self::ReceivedCopy => 2,
            Self::User => 3,
            Self::Reseed => 4,
            Self::RoomHistory => 5,
        }
    }

    fn from_code(code: u8) -> Result<Self, ContentPinStoreError> {
        match code {
            1 => Ok(Self::OutgoingTransfer),
            2 => Ok(Self::ReceivedCopy),
            3 => Ok(Self::User),
            4 => Ok(Self::Reseed),
            5 => Ok(Self::RoomHistory),
            _ => Err(ContentPinStoreError::InvalidRecord),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentPinReference {
    pub owner_id: ContentPinOwnerId,
    pub reason: ContentPinReason,
    pub created_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub retain_until_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentPinRecord {
    pub revision: u64,
    pub content_id: ContentId,
    pub hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    pub references: Vec<ContentPinReference>,
    pub retained_until_ms: u64,
    pub eligible_after_ms: Option<u64>,
    pub last_used_at_ms: u64,
}

impl ContentPinRecord {
    #[must_use]
    pub fn has_live_reference(&self, now_ms: u64) -> bool {
        has_live_reference(self, now_ms)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentLeaseKind {
    Import,
    Download,
    Serve,
}

impl ContentLeaseKind {
    const fn code(self) -> u8 {
        match self {
            Self::Import => 1,
            Self::Download => 2,
            Self::Serve => 3,
        }
    }

    fn from_code(code: u8) -> Result<Self, ContentPinStoreError> {
        match code {
            1 => Ok(Self::Import),
            2 => Ok(Self::Download),
            3 => Ok(Self::Serve),
            _ => Err(ContentPinStoreError::InvalidRecord),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentLease {
    pub content_id: ContentId,
    pub token: ContentLeaseToken,
    pub kind: ContentLeaseKind,
    pub acquired_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentGcClaim {
    pub content_id: ContentId,
    pub token: ContentGcClaimToken,
    pub record_revision: u64,
    pub hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    pub claimed_at_ms: u64,
}

pub struct ContentPinRepository<'store> {
    store: &'store Store,
}

impl<'store> ContentPinRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn get(
        &self,
        content_id: ContentId,
    ) -> Result<Option<ContentPinRecord>, ContentPinStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::CONTENT_PINS)?;
        table
            .get(content_id.as_bytes().as_slice())?
            .map(|value| decode_pin(content_id, value.value()))
            .transpose()
    }

    pub fn list(&self) -> Result<Vec<ContentPinRecord>, ContentPinStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::CONTENT_PINS)?;
        let mut records = Vec::new();
        for row in table.iter()? {
            let (key, value) = row?;
            records.push(decode_pin(decode_content_key(key.value())?, value.value())?);
        }
        if records.len() > MAX_CONTENT_PIN_RECORDS_TOTAL {
            return Err(ContentPinStoreError::RecordQuota);
        }
        Ok(records)
    }

    /// Registers an unowned blob for grace-bound collection without granting ownership.
    pub fn quarantine_orphan(
        &self,
        content_id: ContentId,
        hash: CiphertextBlobHash,
        ciphertext_bytes: u64,
        now_ms: u64,
    ) -> Result<ContentPinRecord, ContentPinStoreError> {
        validate_binding(content_id, hash, ciphertext_bytes)?;
        let write = self.store.database().begin_write()?;
        if read_claim_in_write(&write, content_id)?.is_some() {
            return Err(ContentPinStoreError::GcClaimConflict);
        }
        let current = read_pin_in_write(&write, content_id)?;
        let marker = read_quarantine_marker_in_write(&write, content_id)?;
        let mut record = match (current, marker) {
            (Some(record), Some(marker_hash)) if marker_hash == hash => {
                require_monotonic_time(&record, now_ms)?;
                require_binding(&record, hash, ciphertext_bytes)?;
                if !record.references.is_empty() {
                    return Err(ContentPinStoreError::BindingConflict);
                }
                record
            }
            (Some(_), Some(_)) | (Some(_), None) => {
                return Err(ContentPinStoreError::BindingConflict);
            }
            (None, Some(_)) => return Err(ContentPinStoreError::InvalidRecord),
            (None, None) => {
                enforce_orphan_quarantine_quota(&write, ciphertext_bytes)?;
                ContentPinRecord {
                    revision: 0,
                    content_id,
                    hash,
                    ciphertext_bytes,
                    references: Vec::new(),
                    retained_until_ms: now_ms,
                    eligible_after_ms: None,
                    last_used_at_ms: now_ms,
                }
            }
        };
        if record.eligible_after_ms.is_none() {
            record.revision = next_revision(record.revision)?;
            record.last_used_at_ms = now_ms;
            let retained_until_ms = record.retained_until_ms.max(now_ms);
            record.retained_until_ms = retained_until_ms;
            arm_eligibility_with_floor(&mut record, now_ms, retained_until_ms)?;
            write_pin(&write, &record)?;
        }
        write_quarantine_marker(&write, content_id, hash)?;
        write.commit()?;
        Ok(record)
    }

    /// Caller must hold shared admission access from the process content-operation barrier.
    pub fn add_reference(
        &self,
        content_id: ContentId,
        hash: CiphertextBlobHash,
        ciphertext_bytes: u64,
        reference: ContentPinReference,
        now_ms: u64,
    ) -> Result<ContentPinRecord, ContentPinStoreError> {
        let write = self.store.database().begin_write()?;
        let record = add_reference_in_write(
            &write,
            content_id,
            hash,
            ciphertext_bytes,
            reference,
            now_ms,
        )?;
        write.commit()?;
        Ok(record)
    }

    /// Caller must hold shared admission access from the process content-operation barrier.
    pub fn remove_reference(
        &self,
        content_id: ContentId,
        reference: &ContentPinReference,
        now_ms: u64,
    ) -> Result<Option<ContentPinRecord>, ContentPinStoreError> {
        let write = self.store.database().begin_write()?;
        let removal = remove_reference_in_write(
            &write,
            content_id,
            reference,
            now_ms,
            self.store.content_lease_now_ms(),
        )?;
        write.commit()?;
        Ok(removal.record)
    }

    /// Caller must hold shared admission access from the process content-operation barrier.
    #[allow(clippy::too_many_arguments)]
    pub fn acquire_lease(
        &self,
        content_id: ContentId,
        hash: CiphertextBlobHash,
        ciphertext_bytes: u64,
        token: ContentLeaseToken,
        kind: ContentLeaseKind,
        now_ms: u64,
        lease_ttl_ms: u64,
    ) -> Result<ContentLease, ContentPinStoreError> {
        validate_binding(content_id, hash, ciphertext_bytes)?;
        let lease_now_ms = self.store.content_lease_now_ms();
        let expires_at_ms = lease_expiry(lease_now_ms, lease_ttl_ms)?;
        validate_new_lease(token, lease_now_ms, expires_at_ms)?;
        let write = self.store.database().begin_write()?;
        let pruned = prune_expired_leases_in_write(&write, lease_now_ms)?;
        rearm_pruned_content_in_write(&write, &pruned, Some(content_id), now_ms, lease_now_ms)?;
        if read_claim_in_write(&write, content_id)?.is_some() {
            return Err(ContentPinStoreError::GcClaimConflict);
        }
        if let Some(existing) = read_lease_in_write(&write, token)? {
            let requested = ContentLease {
                content_id,
                token,
                kind,
                acquired_at_ms: lease_now_ms,
                expires_at_ms,
            };
            if existing.content_id == requested.content_id
                && existing.kind == requested.kind
                && existing.expires_at_ms > lease_now_ms
            {
                let record = read_pin_in_write(&write, content_id)?
                    .ok_or(ContentPinStoreError::InvalidRecord)?;
                require_monotonic_time(&record, now_ms)?;
                require_binding(&record, hash, ciphertext_bytes)?;
                ensure_physical_content_owner(&write, content_id, hash, ciphertext_bytes, now_ms)?;
                write.commit()?;
                return Ok(existing);
            }
            return Err(ContentPinStoreError::LeaseTokenConflict);
        }
        let lease_table = write.open_table(schema::CONTENT_LEASES)?;
        if lease_table.len()? >= u64::try_from(MAX_CONTENT_LEASE_RECORDS).unwrap_or(u64::MAX) {
            return Err(ContentPinStoreError::LeaseQuota);
        }
        drop(lease_table);

        let current = read_pin_in_write(&write, content_id)?;
        if let Some(record) = current.as_ref() {
            require_monotonic_time(record, now_ms)?;
            require_binding(record, hash, ciphertext_bytes)?;
        } else {
            enforce_new_content_quota(&write, ciphertext_bytes)?;
        }
        let active = active_leases_in_write(&write, content_id, lease_now_ms)?;
        if active.len() >= MAX_CONTENT_LEASES_PER_CONTENT
            || match kind {
                ContentLeaseKind::Import | ContentLeaseKind::Download => !active.is_empty(),
                ContentLeaseKind::Serve => active
                    .iter()
                    .any(|lease| lease.kind != ContentLeaseKind::Serve),
            }
        {
            return Err(ContentPinStoreError::LeaseUnavailable);
        }
        ensure_physical_content_owner(&write, content_id, hash, ciphertext_bytes, now_ms)?;

        let lease = ContentLease {
            content_id,
            token,
            kind,
            acquired_at_ms: lease_now_ms,
            expires_at_ms,
        };
        let mut record = current.unwrap_or(ContentPinRecord {
            revision: 0,
            content_id,
            hash,
            ciphertext_bytes,
            references: Vec::new(),
            retained_until_ms: 0,
            eligible_after_ms: None,
            last_used_at_ms: now_ms,
        });
        record.revision = next_revision(record.revision)?;
        record.eligible_after_ms = None;
        record.last_used_at_ms = now_ms;
        write_pin(&write, &record)?;
        write_lease(&write, &lease)?;
        write.commit()?;
        Ok(lease)
    }

    /// Caller must hold shared admission access from the process content-operation barrier.
    pub fn renew_lease(
        &self,
        content_id: ContentId,
        token: ContentLeaseToken,
        now_ms: u64,
        lease_ttl_ms: u64,
    ) -> Result<ContentLease, ContentPinStoreError> {
        let lease_now_ms = self.store.content_lease_now_ms();
        let expires_at_ms = lease_expiry(lease_now_ms, lease_ttl_ms)?;
        validate_new_lease(token, lease_now_ms, expires_at_ms)?;
        let write = self.store.database().begin_write()?;
        if read_claim_in_write(&write, content_id)?.is_some() {
            return Err(ContentPinStoreError::GcClaimConflict);
        }
        let mut lease =
            read_lease_in_write(&write, token)?.ok_or(ContentPinStoreError::LeaseMismatch)?;
        if lease.content_id != content_id || lease.expires_at_ms <= lease_now_ms {
            return Err(ContentPinStoreError::LeaseMismatch);
        }
        let mut record =
            read_pin_in_write(&write, content_id)?.ok_or(ContentPinStoreError::InvalidRecord)?;
        require_monotonic_time(&record, now_ms)?;
        ensure_physical_content_owner(
            &write,
            content_id,
            record.hash,
            record.ciphertext_bytes,
            now_ms,
        )?;
        if expires_at_ms <= lease.expires_at_ms {
            write.commit()?;
            return Ok(lease);
        }
        lease.acquired_at_ms = lease_now_ms;
        lease.expires_at_ms = expires_at_ms;
        record.revision = next_revision(record.revision)?;
        record.eligible_after_ms = None;
        record.last_used_at_ms = now_ms;
        write_pin(&write, &record)?;
        write_lease(&write, &lease)?;
        write.commit()?;
        Ok(lease)
    }

    /// Caller must hold shared admission access from the process content-operation barrier.
    pub fn release_lease(
        &self,
        content_id: ContentId,
        token: ContentLeaseToken,
        now_ms: u64,
    ) -> Result<(), ContentPinStoreError> {
        let write = self.store.database().begin_write()?;
        let lease_now_ms = self.store.content_lease_now_ms();
        let lease =
            read_lease_in_write(&write, token)?.ok_or(ContentPinStoreError::LeaseMismatch)?;
        if lease.content_id != content_id {
            return Err(ContentPinStoreError::LeaseMismatch);
        }
        remove_lease(&write, token)?;
        let mut record =
            read_pin_in_write(&write, content_id)?.ok_or(ContentPinStoreError::InvalidRecord)?;
        require_monotonic_time(&record, now_ms)?;
        let claim = read_claim_in_write(&write, content_id)?;
        if claim.is_none() {
            record.revision = next_revision(record.revision)?;
            record.last_used_at_ms = now_ms;
            if !has_live_reference(&record, now_ms)
                && active_lease_count_in_write(&write, content_id, lease_now_ms)? == 0
            {
                remove_physical_content_owner(&write, &record, now_ms, lease_now_ms, false)?;
                arm_eligibility(&mut record, now_ms)?;
            }
            write_pin(&write, &record)?;
        } else if lease.expires_at_ms > lease_now_ms {
            return Err(ContentPinStoreError::GcClaimConflict);
        }
        write.commit()?;
        Ok(())
    }

    pub fn list_active_leases(
        &self,
        content_id: ContentId,
    ) -> Result<Vec<ContentLease>, ContentPinStoreError> {
        let lease_now_ms = self.store.content_lease_now_ms();
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::CONTENT_LEASES)?;
        let mut leases = Vec::new();
        for row in table.iter()? {
            let (key, value) = row?;
            let lease = decode_lease(decode_lease_key(key.value())?, value.value())?;
            if lease.content_id == content_id && lease.expires_at_ms > lease_now_ms {
                leases.push(lease);
            }
        }
        if leases.len() > MAX_CONTENT_LEASES_PER_CONTENT {
            return Err(ContentPinStoreError::LeaseQuota);
        }
        leases.sort_by_key(|lease| *lease.token.as_bytes());
        Ok(leases)
    }

    pub fn active_lease_count(
        &self,
        kind: ContentLeaseKind,
    ) -> Result<usize, ContentPinStoreError> {
        let lease_now_ms = self.store.content_lease_now_ms();
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::CONTENT_LEASES)?;
        let mut count = 0_usize;
        for row in table.iter()? {
            let (key, value) = row?;
            let lease = decode_lease(decode_lease_key(key.value())?, value.value())?;
            if lease.kind == kind && lease.expires_at_ms > lease_now_ms {
                count = count
                    .checked_add(1)
                    .ok_or(ContentPinStoreError::LeaseQuota)?;
            }
        }
        Ok(count)
    }
}

pub(crate) fn add_reference_in_write(
    write: &redb::WriteTransaction,
    content_id: ContentId,
    hash: CiphertextBlobHash,
    ciphertext_bytes: u64,
    reference: ContentPinReference,
    now_ms: u64,
) -> Result<ContentPinRecord, ContentPinStoreError> {
    validate_binding(content_id, hash, ciphertext_bytes)?;
    validate_reference(&reference)?;
    if reference.created_at_ms > now_ms
        || reference
            .expires_at_ms
            .is_some_and(|expires_at_ms| expires_at_ms <= now_ms)
    {
        return Err(ContentPinStoreError::InvalidReference);
    }
    let current = read_pin_in_write(write, content_id)?;
    if let Some(record) = current.as_ref() {
        require_monotonic_time(record, now_ms)?;
        if read_claim_in_write(write, content_id)?.is_some() {
            return Err(ContentPinStoreError::GcClaimConflict);
        }
        require_binding(record, hash, ciphertext_bytes)?;
        if let Some(existing) = record
            .references
            .iter()
            .find(|existing| existing.owner_id == reference.owner_id)
        {
            if existing == &reference {
                let physical_now = crate::physical_blobs::transaction::effective_now_in_write(
                    write,
                    physical_key(hash),
                    now_ms,
                )?;
                crate::physical_blobs::transaction::add_owner_in_write(
                    write,
                    physical_key(hash),
                    ciphertext_bytes,
                    physical_content_owner(content_id),
                    physical_now,
                )?;
                return Ok(record.clone());
            }
            return Err(ContentPinStoreError::ReferenceConflict);
        }
        if record.references.len() >= MAX_CONTENT_PIN_REFERENCES {
            return Err(ContentPinStoreError::ReferenceQuota);
        }
        if record.references.is_empty() {
            enforce_existing_content_quota(write, content_id, ciphertext_bytes)?;
        }
    } else {
        enforce_new_content_quota(write, ciphertext_bytes)?;
    }
    let physical_now = crate::physical_blobs::transaction::effective_now_in_write(
        write,
        physical_key(hash),
        now_ms,
    )?;
    crate::physical_blobs::transaction::add_owner_in_write(
        write,
        physical_key(hash),
        ciphertext_bytes,
        physical_content_owner(content_id),
        physical_now,
    )?;

    let mut record = current.unwrap_or(ContentPinRecord {
        revision: 0,
        content_id,
        hash,
        ciphertext_bytes,
        references: Vec::new(),
        retained_until_ms: 0,
        eligible_after_ms: None,
        last_used_at_ms: now_ms,
    });
    record.revision = next_revision(record.revision)?;
    record.references.push(reference);
    record
        .references
        .sort_by_key(|reference| *reference.owner_id.as_bytes());
    record.eligible_after_ms = None;
    record.last_used_at_ms = now_ms;
    write_pin(write, &record)?;
    remove_quarantine_marker(write, content_id)?;
    Ok(record)
}

pub(crate) struct ContentPinReferenceRemoval {
    pub record: Option<ContentPinRecord>,
    pub removed: bool,
}

pub(crate) fn remove_reference_in_write(
    write: &redb::WriteTransaction,
    content_id: ContentId,
    reference: &ContentPinReference,
    now_ms: u64,
    lease_now_ms: u64,
) -> Result<ContentPinReferenceRemoval, ContentPinStoreError> {
    validate_reference(reference)?;
    let Some(mut record) = read_pin_in_write(write, content_id)? else {
        return Ok(ContentPinReferenceRemoval {
            record: None,
            removed: false,
        });
    };
    require_monotonic_time(&record, now_ms)?;
    if read_claim_in_write(write, content_id)?.is_some() {
        return Err(ContentPinStoreError::GcClaimConflict);
    }
    let Some(position) = record
        .references
        .iter()
        .position(|existing| existing.owner_id == reference.owner_id)
    else {
        return Ok(ContentPinReferenceRemoval {
            record: Some(record),
            removed: false,
        });
    };
    if &record.references[position] != reference {
        return Err(ContentPinStoreError::ReferenceConflict);
    }
    let removed = record.references.remove(position);
    let mut retain_floor = record.retained_until_ms.max(removed.retain_until_ms);
    record.references.retain(|reference| {
        let live = reference
            .expires_at_ms
            .is_none_or(|expires_at_ms| expires_at_ms > now_ms);
        if !live {
            retain_floor = retain_floor.max(reference.retain_until_ms);
        }
        live
    });
    record.retained_until_ms = retain_floor;
    record.revision = next_revision(record.revision)?;
    record.last_used_at_ms = now_ms;
    if !has_live_reference(&record, now_ms) {
        if active_lease_count_in_write(write, content_id, lease_now_ms)? == 0 {
            remove_physical_content_owner(write, &record, now_ms, lease_now_ms, true)?;
            let retained_until_ms = record.retained_until_ms;
            arm_eligibility_with_floor(&mut record, now_ms, retained_until_ms)?;
        }
    }
    write_pin(write, &record)?;
    Ok(ContentPinReferenceRemoval {
        record: Some(record),
        removed: true,
    })
}

pub(crate) fn physical_key(hash: CiphertextBlobHash) -> PhysicalBlobKey {
    PhysicalBlobKey::from_bytes(*hash.as_bytes())
}

pub(crate) fn physical_content_owner(content_id: ContentId) -> PhysicalBlobOwner {
    PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::Content(content_id),
    }
}

pub(crate) fn ensure_physical_content_owner(
    write: &redb::WriteTransaction,
    content_id: ContentId,
    hash: CiphertextBlobHash,
    ciphertext_bytes: u64,
    now_ms: u64,
) -> Result<(), ContentPinStoreError> {
    let key = physical_key(hash);
    let physical_now =
        crate::physical_blobs::transaction::effective_now_in_write(write, key, now_ms)?;
    crate::physical_blobs::transaction::add_owner_in_write(
        write,
        key,
        ciphertext_bytes,
        physical_content_owner(content_id),
        physical_now,
    )?;
    Ok(())
}

pub(crate) fn remove_physical_content_owner(
    write: &redb::WriteTransaction,
    record: &ContentPinRecord,
    now_ms: u64,
    lease_now_ms: u64,
    required: bool,
) -> Result<bool, ContentPinStoreError> {
    let key = physical_key(record.hash);
    let owner = physical_content_owner(record.content_id);
    if !crate::physical_blobs::transaction::has_exact_owner_in_write(write, key, &owner)? {
        if required {
            return Err(ContentPinStoreError::InvalidRecord);
        }
        return Ok(false);
    }
    let physical_now =
        crate::physical_blobs::transaction::effective_now_in_write(write, key, now_ms)?;
    crate::physical_blobs::transaction::remove_owner_with_floor_in_write(
        write,
        key,
        record.ciphertext_bytes,
        &owner,
        physical_now,
        lease_now_ms,
        record.retained_until_ms,
    )?;
    Ok(true)
}

pub(crate) mod persistence;

use persistence::*;

#[derive(Debug, thiserror::Error)]
pub enum ContentPinStoreError {
    #[error("content pin record is invalid")]
    InvalidRecord,
    #[error("content pin reference is invalid")]
    InvalidReference,
    #[error("content lease is invalid")]
    InvalidLease,
    #[error("content binding conflicts with durable hash or size")]
    BindingConflict,
    #[error("content pin owner is already bound to different reference metadata")]
    ReferenceConflict,
    #[error("content pin reference quota exceeded")]
    ReferenceQuota,
    #[error("content pin record quota exceeded")]
    RecordQuota,
    #[error("content ciphertext byte quota exceeded")]
    ByteQuota,
    #[error("content durable metadata quota exceeded")]
    MetadataQuota,
    #[error("content lease quota exceeded")]
    LeaseQuota,
    #[error("content lease is unavailable because an exclusive operation is active")]
    LeaseUnavailable,
    #[error("content lease token is already bound")]
    LeaseTokenConflict,
    #[error("content lease token or content binding does not match")]
    LeaseMismatch,
    #[error("content GC claim conflicts with this operation")]
    GcClaimConflict,
    #[error("content GC operation is not eligible")]
    GcNotEligible,
    #[error("content GC claim token or generation does not match")]
    GcClaimMismatch,
    #[error("content revision overflowed")]
    RevisionOverflow,
    #[error("content time arithmetic overflowed")]
    TimeOverflow,
    #[error("content operation time regressed behind durable state")]
    TimeRegression,
    #[error("content GC candidate limit exceeds its bound")]
    CandidateLimit,
    #[error(transparent)]
    PhysicalBlob(#[from] PhysicalBlobStoreError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<redb::TransactionError> for ContentPinStoreError {
    fn from(error: redb::TransactionError) -> Self {
        Self::Store(StoreError::from(error))
    }
}

impl From<redb::TableError> for ContentPinStoreError {
    fn from(error: redb::TableError) -> Self {
        Self::Store(StoreError::from(error))
    }
}

impl From<redb::StorageError> for ContentPinStoreError {
    fn from(error: redb::StorageError) -> Self {
        Self::Store(StoreError::from(error))
    }
}

impl From<redb::CommitError> for ContentPinStoreError {
    fn from(error: redb::CommitError) -> Self {
        Self::Store(StoreError::from(error))
    }
}

#[cfg(test)]
mod tests;
