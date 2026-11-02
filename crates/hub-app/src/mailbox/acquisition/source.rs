//! Existing pinned sessions retain their selected privacy route; this adapter never resolves hints.
use super::{AcquisitionError, RecordReply};
use hub_core::{
    codec::{CanonicalBytes, decode_canonical_body, encode_canonical_body},
    mailbox::{
        authority::AuthorityRoute,
        ids::StoreId,
        records::RecordKind,
        requests::{RecordGet, RecordReadProof},
        service::StoreIntroduction,
    },
    wire::{Ed25519PublicKey, Ed25519Signature},
};
use hub_crypto::mailbox::{MailboxSigningKey, PersistentDomain, verify_persistent};
use hub_net::protocols::mailbox::{AuthenticatedReader, ClientError, MailboxSession};

/// Injection seam for the existing authenticated shared session, including socket-free tests.
pub trait RecordSource: Sync {
    /// Guarded exact frames, retaining their transport memory reservation through processing.
    type Reply: RecordReply + 'static;
    /// Stable service named by the already verified introduction.
    fn store(&self) -> StoreId;
    /// Existing application service pin, never a relay hint or contact-introduced trust root.
    fn service_key(&self) -> Ed25519PublicKey;
    /// Requests one encrypted page; rejects an oversized complete frame declaration
    /// before allocation or body reads using the supplied wire allowance.
    fn fetch(
        &self,
        id: [u8; 16],
        kind: RecordKind,
        record_id: Option<[u8; 32]>,
        page_index: u32,
        wire_bytes: usize,
    ) -> impl std::future::Future<Output = Result<Self::Reply, ClientError>> + Send;
}
enum Credential {
    Authority {
        session: MailboxSession,
        route: AuthorityRoute,
    },
    Owner(AuthenticatedReader),
}
/// A page source verified against the app's service pin and exact connected endpoint.
/// Its caller uses the existing privacy-aware route/dial path before construction.
pub struct PinnedRecordSource {
    store: StoreId,
    pin: Ed25519PublicKey,
    credential: Credential,
}
impl PinnedRecordSource {
    /// Uses a carried authority route on an existing session. Expired introductions
    /// must first be refreshed with Describe on the same pinned service path.
    pub fn authority(
        session: MailboxSession,
        route: AuthorityRoute,
        pin: Ed25519PublicKey,
        now_ms: u64,
    ) -> Result<Self, AcquisitionError> {
        let route: AuthorityRoute = decode_canonical_body(&encode_canonical_body(&route)?)?;
        let introduction = route.store.decode()?;
        check(&session, &introduction, pin, now_ms)?;
        Ok(Self {
            store: introduction.store_id,
            pin,
            credential: Credential::Authority { session, route },
        })
    }
    /// Uses owner recovery/slot Auth from the same existing connection and current introduction.
    pub fn owner(
        reader: AuthenticatedReader,
        introduction: StoreIntroduction,
        pin: Ed25519PublicKey,
        now_ms: u64,
    ) -> Result<Self, AcquisitionError> {
        check(reader.session(), &introduction, pin, now_ms)?;
        Ok(Self {
            store: introduction.store_id,
            pin,
            credential: Credential::Owner(reader),
        })
    }
}
fn check(
    session: &MailboxSession,
    introduction: &StoreIntroduction,
    pin: Ed25519PublicKey,
    now_ms: u64,
) -> Result<(), AcquisitionError> {
    let introduction: StoreIntroduction =
        decode_canonical_body(&encode_canonical_body(introduction)?)?;
    if introduction.service_key != pin.into_bytes()
        || introduction.endpoint != *session.binding().remote_endpoint()
        || introduction.expires_at < now_ms
    {
        return Err(AcquisitionError::Binding);
    }
    verify_persistent(
        pin,
        PersistentDomain::StoreIntroduction,
        &[],
        &introduction.unsigned_bytes()?,
        introduction.signature,
    )
    .map_err(ClientError::from)?;
    Ok(())
}
impl RecordSource for PinnedRecordSource {
    type Reply = hub_net::protocols::mailbox::ReceivedFrames;
    fn store(&self) -> StoreId {
        self.store
    }
    fn service_key(&self) -> Ed25519PublicKey {
        self.pin
    }
    async fn fetch(
        &self,
        id: [u8; 16],
        kind: RecordKind,
        record_id: Option<[u8; 32]>,
        page_index: u32,
        wire_bytes: usize,
    ) -> Result<Self::Reply, ClientError> {
        let mut request = RecordGet {
            kind,
            record_id,
            page_index,
            read_proof: None,
            ext: Default::default(),
        };
        match &self.credential {
            Credential::Authority { session, route } => {
                if kind != RecordKind::ACCOUNT_AUTHORITY {
                    return Err(ClientError::Authentication);
                }
                request.read_proof = Some(CanonicalBytes::from_value(&RecordReadProof {
                    grant_id: route.read_grant,
                    signature: Ed25519Signature::from_bytes([0; 64]),
                    ext: Default::default(),
                })?);
                let key = MailboxSigningKey::from_seed(route.read_seed.into());
                let request = key.sign_record_get(
                    route.read_grant,
                    request,
                    session.binding().exporter(),
                    &id,
                )?;
                session.record_get_exact(id, &request, wire_bytes).await
            }
            Credential::Owner(reader) => reader.record_get_exact(id, &request, wire_bytes).await,
        }
    }
}
