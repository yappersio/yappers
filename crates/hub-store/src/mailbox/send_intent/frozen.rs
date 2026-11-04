//! First-attempt deadline and deterministic sealing over exact durable inputs.
use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    mailbox::{
        authority::OfflineAuthority,
        copy::{CopyHeader, Wake, size_class_for_inner},
    },
};
use hub_crypto::mailbox::{copy_id, seal_outer};

/// Complete prepared immutable input, committed before any network PUT.
#[derive(Clone)]
pub struct FrozenSend {
    inner: Vec<u8>,
    headers: Vec<CopyHeader>,
}
impl FrozenSend {
    /// Exact whole Inner bytes including pinned authority and all extension fields.
    pub fn inner(&self) -> &[u8] {
        &self.inner
    }
    /// Primary then optional secondary frozen visible headers.
    pub fn headers(&self) -> &[CopyHeader] {
        &self.headers
    }
}
/// Prepares a first storage attempt. Composition age never starts store retention.
/// Already-sealed packet/own-history bytes are supplied unchanged; this does no resealing.
pub fn materialize_send(
    row: &ClientSendRow,
    artifact: &[u8],
    authority: Option<CanonicalBytes<OfflineAuthority, 3896>>,
    corrected_now_ms: u64,
    wake: Wake,
) -> MailboxResult<FrozenSend> {
    if row.inner_hash.is_some() {
        return Err(MailboxError::ImmutableConflict);
    }
    if matches!(
        row.phase,
        SendPhase::CANCEL_PENDING
            | SendPhase::CANCELED
            | SendPhase::EXPIRED
            | SendPhase::PROTECTION_INCOMPLETE
            | SendPhase::INTEGRITY_BLOCKED
            | SendPhase::FEATURE_UNAVAILABLE
    ) {
        return Err(MailboxError::InvalidInput(
            "terminal send cannot materialize",
        ));
    }
    if row.destinations.is_empty() {
        return Err(MailboxError::PendingAuthority);
    }
    let binding = artifact::bind(row, artifact)?;
    if let Some(authority) = &authority
        && authority.decode()?.artifact_hash != *blake3::hash(artifact).as_bytes()
    {
        return Err(MailboxError::ImmutableConflict);
    }
    if row.artifact_hash != [0; 32] && row.artifact_hash != *blake3::hash(artifact).as_bytes() {
        return Err(MailboxError::ImmutableConflict);
    }
    if matches!(row.kind, InnerKind::OWN_HISTORY | InnerKind::RECEIPT) && wake != Wake::NONE {
        return Err(MailboxError::InvalidInput("soft carrier wake must be none"));
    }
    let retention = row
        .destinations
        .as_slice()
        .iter()
        .map(|d| Ok(u64::from(d.decode()?.ticket.decode()?.retention_seconds)))
        .collect::<MailboxResult<Vec<_>>>()?
        .into_iter()
        .min()
        .ok_or(MailboxError::PendingAuthority)?;
    let lifetime = retention
        .min(u64::from(
            hub_core::mailbox::provisioning::MAX_RETENTION_SECONDS,
        ))
        .checked_mul(1000)
        .and_then(|n| n.checked_sub(hub_core::limits::ALLOWED_CLOCK_SKEW_MS))
        .ok_or(MailboxError::InvalidInput("retention cannot cover skew"))?;
    let mut not_after = corrected_now_ms
        .checked_add(lifetime)
        .ok_or(MailboxError::InvalidInput("deadline overflow"))?;
    for expiry in row.intrinsic_expiry_ms.into_iter().chain(binding.expiry) {
        not_after = not_after.min(expiry);
    }
    if not_after <= corrected_now_ms {
        return Err(MailboxError::InvalidInput("artifact has expired"));
    }
    let inner = encode_canonical_body(&Inner {
        kind: row.kind,
        not_after,
        authority,
        artifact: BoundedBytes::new(artifact.to_vec())
            .map_err(|_| MailboxError::InvalidInput("artifact too large"))?,
        ext: Default::default(),
    })?;
    let _: Inner = decode_canonical_body(&inner)?;
    let headers = row
        .destinations
        .as_slice()
        .iter()
        .map(|d| {
            header(
                row,
                &d.decode()?.ticket.decode()?,
                not_after,
                wake,
                inner.len(),
            )
        })
        .collect::<MailboxResult<Vec<_>>>()?;
    Ok(FrozenSend { inner, headers })
}
pub(super) fn header(
    row: &ClientSendRow,
    ticket: &StoreTicket,
    not_after: u64,
    wake: Wake,
    inner_len: usize,
) -> MailboxResult<CopyHeader> {
    let size_class = size_class_for_inner(inner_len)
        .map_err(|_| MailboxError::InvalidInput("inner exceeds padding classes"))?;
    Ok(CopyHeader {
        copy_id: copy_id(
            &ticket.copy_key,
            ticket.store_id,
            row.logical_id.as_bytes(),
            row.revision,
            row.kind.code(),
        )?,
        grant_id: ticket.grant_id,
        epoch: ticket.epoch,
        not_after,
        wake,
        size_class,
        ext: Default::default(),
    })
}
impl MailboxRepository<'_> {
    /// Atomically freezes Inner, every named store header and pool charge; exact replays are safe.
    pub fn freeze_send(
        &self,
        key: SendKey,
        expected: u64,
        frozen: &FrozenSend,
    ) -> MailboxResult<ClientSendRow> {
        let tx = crate::durable_write(&self.store.database())?;
        let row = freeze_send_in_write(&tx, key, expected, frozen)?;
        tx.commit()?;
        Ok(row)
    }
    /// Reconstructs the same outer copy from persisted inputs, without fresh entropy or timestamps.
    pub fn sealed_send_copy(&self, key: SendKey, store: StoreId) -> MailboxResult<Copy> {
        if key.kind == InnerKind::RECEIPT
            && self.receipt_preference(key.account)?
                == super::super::receipt_intent::ReceiptPreference::Disabled
        {
            return Err(MailboxError::InvalidInput("outward receipts are disabled"));
        }
        let intent = self.load_send(key)?.ok_or(MailboxError::NotFound)?;
        if matches!(
            intent.row.phase,
            SendPhase::CANCEL_PENDING
                | SendPhase::CANCELED
                | SendPhase::EXPIRED
                | SendPhase::PROTECTION_INCOMPLETE
                | SendPhase::FEATURE_UNAVAILABLE
                | SendPhase::INTEGRITY_BLOCKED
        ) {
            return Err(MailboxError::InvalidInput(
                "send work cannot start another PUT",
            ));
        }
        let inner = intent.inner.ok_or(MailboxError::NotFound)?;
        let destination = intent
            .row
            .destinations
            .as_slice()
            .iter()
            .map(|v| v.decode())
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .find(|d| d.ticket.decode().is_ok_and(|t| t.store_id == store))
            .ok_or(MailboxError::NotFound)?;
        let ticket = destination.ticket.decode()?;
        if destination.unavailable
            || destination.prior.as_slice().iter().any(|prior| {
                prior
                    .decode()
                    .is_ok_and(|prior| prior.uncertain || prior.committed)
            })
        {
            return Err(MailboxError::InvalidInput(
                "prior outer identity requires Status before PUT",
            ));
        }
        let header = destination
            .header
            .ok_or(MailboxError::Integrity("missing frozen header"))?;
        let sealed = seal_outer(
            hub_core::wire::X25519PublicKey::from_bytes(ticket.outer_key),
            store,
            header.as_bytes(),
            &inner,
            &intent.row.intent_seed,
        )?;
        Ok(Copy {
            header,
            enc: sealed.enc,
            ciphertext: BoundedBytes::new(sealed.ciphertext)
                .map_err(|_| MailboxError::Integrity("outer class size"))?,
            ext: Default::default(),
        })
    }
}

pub(crate) fn freeze_send_in_write(
    tx: &redb::WriteTransaction,
    key: SendKey,
    expected: u64,
    frozen: &FrozenSend,
) -> MailboxResult<ClientSendRow> {
    let inner: Inner = decode_canonical_body(&frozen.inner)?;
    let old = persistence::load(tx, key)?;
    if let Some(bytes) = tx
        .open_table(schema::MAILBOX_SEND_INNER)?
        .get(key.encode().as_slice())?
        .map(|v| v.value().to_vec())
    {
        if bytes != frozen.inner
            || old
                .destinations
                .as_slice()
                .iter()
                .map(|v| {
                    Ok(v.decode()?
                        .header
                        .ok_or(MailboxError::Integrity("missing frozen header"))?
                        .decode()?)
                })
                .collect::<MailboxResult<Vec<_>>>()?
                != frozen.headers
        {
            return Err(MailboxError::ImmutableConflict);
        }
        return Ok(old);
    }
    if old.generation != expected {
        return Err(MailboxError::StateChanged);
    }
    if matches!(
        old.phase,
        SendPhase::CANCEL_PENDING
            | SendPhase::CANCELED
            | SendPhase::EXPIRED
            | SendPhase::PROTECTION_INCOMPLETE
            | SendPhase::INTEGRITY_BLOCKED
            | SendPhase::FEATURE_UNAVAILABLE
    ) {
        return Err(MailboxError::InvalidInput("terminal send cannot freeze"));
    }
    if old.inner_hash.is_some()
        || inner.kind != old.kind
        || old.destinations.len() != frozen.headers.len()
        || frozen.headers.is_empty()
    {
        return Err(MailboxError::ImmutableConflict);
    }
    let artifact_hash = *blake3::hash(inner.artifact.as_slice()).as_bytes();
    let binding = artifact::bind(&old, inner.artifact.as_slice())?;
    if old
        .intrinsic_expiry_ms
        .into_iter()
        .chain(binding.expiry)
        .any(|expiry| inner.not_after > expiry)
    {
        return Err(MailboxError::ImmutableConflict);
    }
    if old.artifact_hash != [0; 32] && old.artifact_hash != artifact_hash {
        return Err(MailboxError::ImmutableConflict);
    }
    let mut row = old.clone();
    if row.target_manifest == [0; 32]
        && let Some(manifest) = binding.manifest
    {
        row.target_manifest = manifest;
    }
    if row.targets.is_empty()
        && let Some(targets) = binding.targets
    {
        row.targets = targets;
    }
    row.intrinsic_expiry_ms = match (row.intrinsic_expiry_ms, binding.expiry) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let mut destinations = Vec::new();
    for (stored, h) in old.destinations.as_slice().iter().zip(&frozen.headers) {
        let mut d = stored.decode()?;
        let ticket = d.ticket.decode()?;
        let expected_header = header(&old, &ticket, inner.not_after, h.wake, frozen.inner.len())?;
        if h != &expected_header
            || matches!(old.kind, InnerKind::OWN_HISTORY | InnerKind::RECEIPT)
                && h.wake != Wake::NONE
        {
            return Err(MailboxError::ImmutableConflict);
        }
        d.header = Some(CanonicalBytes::from_value(h)?);
        destinations.push(CanonicalBytes::from_value(&d)?);
    }
    row.destinations =
        BoundedVec::new(destinations).map_err(|_| MailboxError::InvalidInput("too many stores"))?;
    row.artifact_hash = artifact_hash;
    row.not_after = Some(inner.not_after);
    row.inner_hash = Some(*blake3::hash(&frozen.inner).as_bytes());
    row.generation = row
        .generation
        .checked_add(1)
        .ok_or(MailboxError::Integrity("send generation"))?;
    material::replace(tx, &old, &inner, &frozen.inner)?;
    persistence::reserve_metadata(&mut row)?;
    persistence::save(tx, Some(&old), &row)?;
    Ok(row)
}
