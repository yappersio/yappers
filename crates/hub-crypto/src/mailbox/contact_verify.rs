//! First-contact signatures and current-manifest device binding. No I/O. I15/I21:
//! callers supply the complete latest manifest after accepted governance validation;
//! a retained pinned snapshot is never sufficient to authorize a stranger.

use std::collections::BTreeSet;

use hub_core::{
    ids::AccountId,
    mailbox::{
        authority::AuthorityLocator,
        ids::StoreId,
        request::{RequestBootstrap, RequestPlain, TicketExchange},
        ticket::{ContactTicket, DeviceCertificate},
    },
    manifest::DeviceManifest,
    wire::{Ed25519PublicKey, X25519PublicKey},
};
use zeroize::Zeroizing;

use super::{
    MailboxSigningKey, PersistentDomain, VerifiedDeviceCertificate, authority_access_hash,
    verify_certificate, verify_persistent, verify_request_bootstrap,
};
use crate::{CryptoError, provider};

/// Verifies root request keys against latest authority access and pinned services.
/// Introduction expiry does not unpin a service; expired endpoints are refresh-only.
pub fn verify_bootstrap_access(
    account: AccountId,
    bootstrap: &RequestBootstrap,
    locator: &AuthorityLocator,
    pinned_service: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<(), CryptoError> {
    crate::canonical::understood_body(bootstrap)?;
    crate::canonical::understood_body(locator)?;
    verify_request_bootstrap(
        account,
        &bootstrap
            .unsigned_bytes()
            .map_err(crate::canonical::error)?,
        bootstrap.root_signature,
    )?;
    provider::validate_hpke_public_key(X25519PublicKey::from_bytes(bootstrap.request_key))?;
    let stores = verify_latest_locator(locator, &|store| {
        pinned_service(store).or_else(|| {
            locator
                .routes
                .as_slice()
                .iter()
                .filter_map(|route| route.decode().ok())
                .filter_map(|route| route.store.decode().ok())
                .find(|intro| intro.store_id == store)
                .map(|intro| Ed25519PublicKey::from_bytes(intro.service_key))
        })
    })?;
    let mut tuples = Vec::new();
    for bytes in locator.routes.as_slice() {
        let route = bytes.decode().map_err(crate::canonical::error)?;
        let introduction = route.store.decode().map_err(crate::canonical::error)?;
        let read_key = MailboxSigningKey::from_seed(Zeroizing::new(route.read_seed)).public_key();
        // The private allocation binding is checked at registration. Here the
        // root-signed access hash below authenticates this exact ID/key tuple.
        let mut tuple = Vec::with_capacity(96);
        tuple.extend_from_slice(introduction.store_id.as_bytes());
        tuple.extend_from_slice(&introduction.service_key);
        tuple.extend_from_slice(route.read_grant.as_bytes());
        tuple.extend_from_slice(read_key.as_bytes());
        tuples.push(
            tuple
                .try_into()
                .map_err(|_| CryptoError::InvalidProtocolBody)?,
        );
    }
    if authority_access_hash(&locator.seal_key, &tuples)? != bootstrap.authority_access_hash {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    for bytes in bootstrap.entries.as_slice() {
        let entry = bytes.decode().map_err(crate::canonical::error)?;
        if !stores.contains(&entry.store_id) {
            return Err(CryptoError::SigningIdentityMismatch);
        }
    }
    Ok(())
}

/// Authenticates exact R and its supplied decoded certificate before any authority fetch.
/// This proves root-certified authorship only, never current membership, freshness
/// or contact consent. The certificate must be byte-identical to R's own child.
pub fn verify_request_author<'a>(
    request: &RequestPlain,
    expected_recipient: AccountId,
    certificate: &'a DeviceCertificate,
) -> Result<VerifiedDeviceCertificate<'a>, CryptoError> {
    crate::canonical::understood_body(request)?;
    if request.recipient != expected_recipient
        || request.sender == request.recipient
        || request.ext.author_manifest_id.is_none()
        || hub_core::codec::encode_canonical_body(certificate)
            .map_err(crate::canonical::error)?
            .as_slice()
            != request
                .mailbox()
                .map_err(crate::canonical::error)?
                .certificate
                .as_bytes()
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    let verified = verify_certificate(request.sender, certificate)?;
    verify_persistent(
        verified.signing_key(),
        PersistentDomain::Request,
        &[request.sender.as_bytes()],
        &request.unsigned_bytes().map_err(crate::canonical::error)?,
        request.signature,
    )?;
    Ok(verified)
}

/// Verifies sender/request/reply signatures and active membership in the supplied current manifest.
/// Caller must have fetched the locator's latest complete snapshot and accepted its governance;
/// its active_devices must exclude pending certificates until DEVICE_ACTIVATED is accepted.
/// The caller also rejects requests whose created_at + REQUEST_LIFETIME_MS has elapsed
/// against corrected current time. This pure function does not establish freshness or expiry.
pub fn verify_request_for_current_manifest(
    request: &RequestPlain,
    expected_recipient: AccountId,
    current: &DeviceManifest,
    pinned_service: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<(), CryptoError> {
    if let Some(bytes) = &request.ext.direct_card {
        let signer = super::verify_live_request_signature(request, expected_recipient)?;
        let card =
            hub_core::codec::decode_canonical_body::<hub_core::hub_card::HubCard>(bytes.as_slice())
                .map_err(crate::canonical::error)?;
        if current.id_body.account_id != request.sender
            || !current
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| {
                    entry.device_id == signer.device_id
                        && entry.device_generation == signer.device_generation
                        && entry.signing_public_key == signer.signing_key
                        && entry.iroh_endpoint_id == card.unsigned.iroh_endpoint_id
                })
        {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        if let Some(route) = &card.unsigned.route {
            crate::signing::verify_device_route_signature(signer.signing_key, route)?;
        }
        return Ok(());
    }
    let certificate = request
        .mailbox()
        .map_err(crate::canonical::error)?
        .certificate
        .decode()
        .map_err(crate::canonical::error)?;
    let verified = verify_request_author(request, expected_recipient, &certificate)?;
    require_current_device(&verified, current)?;
    let locator = request
        .mailbox()
        .map_err(crate::canonical::error)?
        .authority
        .decode()
        .map_err(crate::canonical::error)?;
    let bootstrap = request
        .mailbox()
        .map_err(crate::canonical::error)?
        .sender_bootstrap
        .decode()
        .map_err(crate::canonical::error)?;
    verify_bootstrap_access(request.sender, &bootstrap, &locator, &pinned_service)?;
    let ticket = request
        .mailbox()
        .map_err(crate::canonical::error)?
        .reply_ticket
        .decode()
        .map_err(crate::canonical::error)?;
    if ticket.ext.provider_revision.is_some_and(|revision| {
        revision != bootstrap.ext.authority_epoch.unwrap_or(bootstrap.epoch)
    }) {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    verify_contact_ticket(&verified, expected_recipient, &ticket)?;
    let access = verify_peer_mailbox_access(request.sender, &bootstrap, &locator)?;
    require_ticket_sources(
        &ticket,
        &verify_latest_locator(&locator, &|store| access.pin(store))?,
    )?;
    Ok(())
}

/// Verifies an exchange under the current sender membership before installing its ticket.
/// Caller supplies accepted latest governance. Its active_devices must exclude
/// pending certificates until their matching DEVICE_ACTIVATED has been accepted.
pub fn verify_exchange_for_current_manifest(
    exchange: &TicketExchange,
    expected_recipient: AccountId,
    current: &DeviceManifest,
    pinned_service: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<(), CryptoError> {
    crate::canonical::understood_body(exchange)?;
    if exchange.recipient != expected_recipient {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    let certificate = exchange
        .certificate
        .decode()
        .map_err(crate::canonical::error)?;
    let verified = verify_certificate(exchange.sender, &certificate)?;
    require_current_device(&verified, current)?;
    let locator = exchange
        .authority
        .decode()
        .map_err(crate::canonical::error)?;
    let authorized = exchange
        .ext
        .bootstrap
        .as_ref()
        .map(|bootstrap| {
            verify_peer_mailbox_access(
                exchange.sender,
                &bootstrap.decode().map_err(crate::canonical::error)?,
                &locator,
            )
        })
        .transpose()?;
    let stores = verify_latest_locator(&locator, &|store| {
        authorized
            .as_ref()
            .and_then(|access| access.pin(store))
            .or_else(|| pinned_service(store))
    })?;
    let ticket = exchange.ticket.decode().map_err(crate::canonical::error)?;
    if ticket.ext.provider_revision.is_some() && authorized.is_none() {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    if let Some(access) = &authorized
        && ticket.ext.provider_revision != Some(access.revision())
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    verify_contact_ticket(&verified, expected_recipient, &ticket)?;
    require_ticket_sources(&ticket, &stores)?;
    verify_persistent(
        verified.signing_key(),
        PersistentDomain::TicketExchange,
        &[exchange.sender.as_bytes(), exchange.recipient.as_bytes()],
        &exchange.unsigned_bytes().map_err(crate::canonical::error)?,
        exchange.signature,
    )
}

/// Root-authenticated per-peer receiving services. This never changes global service trust.
pub struct VerifiedPeerMailboxAccess {
    locator: AuthorityLocator,
    pins: std::collections::BTreeMap<StoreId, Ed25519PublicKey>,
    revision: u32,
}
impl VerifiedPeerMailboxAccess {
    /// Root-bound service key for this peer's receiving routes only.
    pub fn pin(&self, store: StoreId) -> Option<Ed25519PublicKey> {
        self.pins.get(&store).copied()
    }
    /// Root-bound authority-access generation.
    pub const fn revision(&self) -> u32 {
        self.revision
    }
    /// Exact authority read routes authenticated by the root signature.
    pub fn locator(&self) -> &AuthorityLocator {
        &self.locator
    }
}

/// Checks the existing root bootstrap commitment before dialing a newly introduced service.
pub fn verify_peer_mailbox_access(
    account: AccountId,
    bootstrap: &RequestBootstrap,
    locator: &AuthorityLocator,
) -> Result<VerifiedPeerMailboxAccess, CryptoError> {
    let mut pins = std::collections::BTreeMap::new();
    for route in locator.routes.as_slice() {
        let introduction = route
            .decode()
            .map_err(crate::canonical::error)?
            .store
            .decode()
            .map_err(crate::canonical::error)?;
        pins.insert(
            introduction.store_id,
            Ed25519PublicKey::from_bytes(introduction.service_key),
        );
    }
    verify_bootstrap_access(account, bootstrap, locator, |store| {
        pins.get(&store).copied()
    })?;
    Ok(VerifiedPeerMailboxAccess {
        locator: locator.clone(),
        pins,
        revision: bootstrap.ext.authority_epoch.unwrap_or(bootstrap.epoch),
    })
}

/// Verifies a ticket's exact issuer and intended contact; current membership is checked separately.
/// A pending certificate alone is insufficient: the caller must require its accepted activation.
pub fn verify_contact_ticket(
    issuer: &VerifiedDeviceCertificate<'_>,
    contact: AccountId,
    ticket: &ContactTicket,
) -> Result<(), CryptoError> {
    crate::canonical::understood_body(ticket)?;
    let certificate = issuer.certificate();
    if ticket.issuer_device != certificate.device_id
        || ticket.issuer_generation != certificate.device_generation
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    verify_persistent(
        issuer.signing_key(),
        PersistentDomain::Ticket,
        &[issuer.account().as_bytes(), contact.as_bytes()],
        &ticket.unsigned_bytes().map_err(crate::canonical::error)?,
        ticket.signature,
    )?;
    for bytes in ticket.stores.as_slice() {
        let store = bytes.decode().map_err(crate::canonical::error)?;
        provider::validate_hpke_public_key(X25519PublicKey::from_bytes(store.outer_key))?;
    }
    Ok(())
}

/// Verifies a restored/synchronized ticket using its issuer in complete accepted latest governance.
/// A received ticket does not carry a certificate; this never manufactures one or accepts an old pinned snapshot.
pub fn verify_ticket_for_current_manifest(
    issuer: AccountId,
    contact: AccountId,
    ticket: &ContactTicket,
    current: &DeviceManifest,
) -> Result<(), CryptoError> {
    crate::canonical::understood_body(ticket)?;
    crate::canonical::understood_body(current)?;
    current
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if current.id_body.account_id != issuer {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    let device = current
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|device| {
            device.device_id == ticket.issuer_device
                && device.device_generation == ticket.issuer_generation
        })
        .ok_or(CryptoError::SigningIdentityMismatch)?;
    verify_persistent(
        device.signing_public_key,
        PersistentDomain::Ticket,
        &[issuer.as_bytes(), contact.as_bytes()],
        &ticket.unsigned_bytes().map_err(crate::canonical::error)?,
        ticket.signature,
    )?;
    for store in ticket.stores.as_slice() {
        provider::validate_hpke_public_key(X25519PublicKey::from_bytes(
            store.decode().map_err(crate::canonical::error)?.outer_key,
        ))?;
    }
    Ok(())
}

/// Verifies a recovered capability against complete current issuer governance and existing service pins.
pub fn verify_received_ticket_for_current_manifest(
    contact: AccountId,
    received: &hub_core::mailbox::sync_types::ReceivedTicket,
    current: &DeviceManifest,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<(), CryptoError> {
    crate::canonical::understood_body(received)?;
    let ticket = received.ticket.decode().map_err(crate::canonical::error)?;
    verify_ticket_for_current_manifest(received.peer, contact, &ticket, current)?;
    let locator = received
        .authority
        .decode()
        .map_err(crate::canonical::error)?;
    let authorized = received
        .ext
        .bootstrap
        .as_ref()
        .map(|bootstrap| {
            verify_peer_mailbox_access(
                received.peer,
                &bootstrap.decode().map_err(crate::canonical::error)?,
                &locator,
            )
        })
        .transpose()?;
    if ticket.ext.provider_revision.is_some() && authorized.is_none() {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    if let Some(access) = &authorized
        && ticket.ext.provider_revision != Some(access.revision())
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    require_ticket_sources(
        &ticket,
        &verify_latest_locator(&locator, &|store| {
            authorized
                .as_ref()
                .and_then(|access| access.pin(store))
                .or_else(|| pins(store))
        })?,
    )
}

fn require_current_device(
    verified: &VerifiedDeviceCertificate<'_>,
    current: &DeviceManifest,
) -> Result<(), CryptoError> {
    crate::canonical::understood_body(current)?;
    current
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let certificate = verified.certificate();
    if current.id_body.account_id != verified.account()
        || !current
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == certificate.device_id
                    && entry.device_generation == certificate.device_generation
                    && entry.signing_public_key.as_bytes() == &certificate.signing_key
                    && entry.encryption_public_key.as_bytes() == &certificate.encryption_key
            })
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    Ok(())
}

fn verify_latest_locator(
    locator: &AuthorityLocator,
    pins: &impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<BTreeSet<StoreId>, CryptoError> {
    crate::canonical::understood_body(locator)?;
    if !locator.is_latest() {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let mut stores = BTreeSet::new();
    for bytes in locator.routes.as_slice() {
        let route = bytes.decode().map_err(crate::canonical::error)?;
        let introduction = route.store.decode().map_err(crate::canonical::error)?;
        let pinned = pins(introduction.store_id).ok_or(CryptoError::SigningIdentityMismatch)?;
        if pinned.as_bytes() != &introduction.service_key {
            return Err(CryptoError::SigningIdentityMismatch);
        }
        verify_persistent(
            pinned,
            PersistentDomain::StoreIntroduction,
            &[],
            &introduction
                .unsigned_bytes()
                .map_err(crate::canonical::error)?,
            introduction.signature,
        )?;
        stores.insert(introduction.store_id);
    }
    Ok(stores)
}

fn require_ticket_sources(
    ticket: &ContactTicket,
    sources: &BTreeSet<StoreId>,
) -> Result<(), CryptoError> {
    for bytes in ticket.stores.as_slice() {
        let store = bytes.decode().map_err(crate::canonical::error)?;
        if !sources.contains(&store.store_id) {
            return Err(CryptoError::SigningIdentityMismatch);
        }
    }
    Ok(())
}
