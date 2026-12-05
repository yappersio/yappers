//! Private link previews, the sender's half (`hub_core::link_preview`): one link's preview,
//! asked of a mailbox host's link preview service over its own authenticated iroh ALPN, never
//! of the site itself. The service fetches the page; this device only re-checks and
//! re-encodes what it answers. A service that does not answer means no preview: the message
//! goes out without one, and nothing here ever fetches the page directly.
//!
//! The hosts asked are the account's own mailbox providers only, at most
//! [`PREVIEW_HOST_TRIES`] of them: a host serves previews only to endpoints that authenticated
//! on its mailbox, which this account's endpoint does on its own providers alone.

use crate::HubApp;
use hub_core::{
    bounded::BoundedString,
    codec::OpaqueExtensions,
    direct_message::DirectMessageAttachment,
    limits::CHANNEL_OBJECT_IDENTITY_BYTES,
    link_preview::{
        LINK_PREVIEW_THUMBNAIL_BYTES, LinkPreview, LinkPreviewOutcome, LinkPreviewRequest,
        LinkPreviewResponse, PreviewAttachment, is_private_link, preview_request_url,
        preview_url_is_valid,
    },
    wire::WireVersion,
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{IrohEndpoint, IrohEndpointAddr, IrohEndpointId};

/// How many preview hosts one preview tries before it gives up.
pub const PREVIEW_HOST_TRIES: usize = 2;

/// A preview ready to embed: its texts (its `thumbnail` index still unset) and, when the page
/// had an image, a fresh JPEG thumbnail of at most
/// [`hub_core::link_preview::LINK_PREVIEW_THUMBNAIL_BYTES`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutgoingLinkPreview {
    pub preview: LinkPreview,
    pub thumbnail: Option<Vec<u8>>,
}

/// One preview host to dial: an endpoint and the relays its catalog entry trusts.
#[derive(Clone, Debug)]
pub struct PreviewHost {
    pub endpoint: IrohEndpointId,
    pub relays: Vec<iroh::RelayUrl>,
}

impl PreviewHost {
    fn address(&self) -> IrohEndpointAddr {
        self.relays
            .iter()
            .fold(IrohEndpointAddr::new(self.endpoint), |address, relay| {
                address.with_relay_url(relay.clone())
            })
    }
}

impl HubApp {
    /// The mailbox hosts this account may ask for a link preview: the endpoints of its own
    /// mailbox providers, in their order, and no other store of the catalog.
    #[must_use]
    pub fn link_preview_hosts(&self) -> Vec<PreviewHost> {
        let Ok(catalog) = self.mailbox_catalog() else {
            return Vec::new();
        };
        let providers = self.mailbox_providers().unwrap_or_default();
        let mut hosts = Vec::new();
        for store in providers
            .into_iter()
            .filter_map(|provider| catalog.get(provider))
        {
            for endpoint in store.endpoints() {
                if hosts
                    .iter()
                    .any(|host: &PreviewHost| host.endpoint == *endpoint)
                {
                    continue;
                }
                hosts.push(PreviewHost {
                    endpoint: *endpoint,
                    relays: store.trusted_relays().to_vec(),
                });
            }
        }
        hosts
    }
}

/// Asks `hosts`, in order and at most [`PREVIEW_HOST_TRIES`] of them, for `url`'s preview.
/// `None` when the url is not previewable, every host refused or failed, or the page said
/// nothing to show.
pub async fn fetch_outgoing_link_preview(
    endpoint: &IrohEndpoint,
    hosts: &[PreviewHost],
    url: &str,
) -> Option<OutgoingLinkPreview> {
    if !preview_url_is_valid(url) || is_private_link(url) {
        return None;
    }
    let mut request_id = [0_u8; 16];
    OsEntropy.fill(&mut request_id).ok()?;
    let request = LinkPreviewRequest {
        version: WireVersion::new(),
        request_id,
        // The fragment never leaves the device; the card still names the link as written.
        url: BoundedString::new(preview_request_url(url).to_owned()).ok()?,
        ext: OpaqueExtensions::default(),
    };
    for host in hosts.iter().take(PREVIEW_HOST_TRIES) {
        let _trust = hub_net::trust_relays_for_attempt(
            endpoint.id(),
            host.endpoint,
            host.relays.iter().cloned(),
        );
        let answer = hub_net::protocols::link_preview::fetch_link_preview(
            endpoint,
            host.address(),
            request.clone(),
        )
        .await;
        match answer {
            Ok(response) if response.outcome == LinkPreviewOutcome::PREVIEW => {
                return outgoing_preview(url, response).await;
            }
            // A refusal is about the url: another host refuses it as well.
            Ok(response) if response.outcome == LinkPreviewOutcome::REFUSED => return None,
            Ok(_) | Err(_) => {}
        }
    }
    None
}

/// Swarm only: asks each of `hosts` once for `url`'s preview and answers what each said: the
/// outcome byte of an answer, or the error that ended the ask, so a probe tells a host without
/// the preview service from one that answered.
#[cfg(feature = "swarm-hooks")]
pub async fn probe_link_preview_hosts(
    endpoint: &IrohEndpoint,
    hosts: &[PreviewHost],
    url: &str,
) -> Vec<Result<u8, String>> {
    let mut answers = Vec::new();
    for host in hosts {
        let mut request_id = [0_u8; 16];
        if OsEntropy.fill(&mut request_id).is_err() {
            answers.push(Err("entropy".to_owned()));
            continue;
        }
        let Ok(url) = BoundedString::new(url.to_owned()) else {
            answers.push(Err("url".to_owned()));
            continue;
        };
        let request = LinkPreviewRequest {
            version: WireVersion::new(),
            request_id,
            url,
            ext: OpaqueExtensions::default(),
        };
        let _trust = hub_net::trust_relays_for_attempt(
            endpoint.id(),
            host.endpoint,
            host.relays.iter().cloned(),
        );
        answers.push(
            hub_net::protocols::link_preview::fetch_link_preview(endpoint, host.address(), request)
                .await
                .map(|response| response.outcome.0)
                .map_err(|error| error.to_string()),
        );
    }
    answers
}

/// The preview a service's answer makes: its texts cleaned again, and its image decoded and
/// re-encoded here, so nothing the host sent reaches a message unchecked. An image larger than a
/// thumbnail is not decoded at all ([`hub_link_preview::reencode_thumbnail`]).
pub async fn outgoing_preview(
    url: &str,
    response: LinkPreviewResponse,
) -> Option<OutgoingLinkPreview> {
    let thumbnail = match response.image {
        Some(image) => {
            let bytes = image.as_slice().to_vec();
            tokio::task::spawn_blocking(move || hub_link_preview::reencode_thumbnail(&bytes))
                .await
                .ok()
                .and_then(Result::ok)
                .filter(|bytes| !bytes.is_empty() && bytes.len() <= LINK_PREVIEW_THUMBNAIL_BYTES)
        }
        None => None,
    };
    let preview = LinkPreview::from_parts(
        url,
        response.title.as_ref().map(BoundedString::as_str),
        response.description.as_ref().map(BoundedString::as_str),
        response.site_name.as_ref().map(BoundedString::as_str),
        // A placeholder while it is checked: a thumbnail alone is something to show.
        thumbnail.as_ref().map(|_| 0),
    )
    .ok()?;
    Some(OutgoingLinkPreview {
        preview: LinkPreview {
            thumbnail: None,
            ..preview
        },
        thumbnail,
    })
}

/// A DM's files as a preview check reads them.
pub(crate) fn dm_preview_attachments(
    attachments: &[DirectMessageAttachment],
) -> Vec<PreviewAttachment<'_>> {
    attachments
        .iter()
        .map(|attachment| PreviewAttachment {
            media_type: attachment.media_type.as_str(),
            file_name: attachment.file_name.as_str(),
            plaintext_bytes: attachment.plaintext_bytes,
        })
        .collect()
}

/// A Space file as a preview check reads it. A Space reference's plaintext count includes the
/// channel object's identity prefix before the file; every reader takes off the prefix's bound
/// ([`CHANNEL_OBJECT_IDENTITY_BYTES`]), so all agree on the same rule.
pub(crate) fn space_preview_attachment<'a>(
    media_type: &'a str,
    file_name: &'a str,
    reference_plaintext_bytes: u64,
) -> PreviewAttachment<'a> {
    PreviewAttachment {
        media_type,
        file_name,
        plaintext_bytes: reference_plaintext_bytes
            .saturating_sub(CHANNEL_OBJECT_IDENTITY_BYTES as u64),
    }
}

/// The preview a reader shows for a message saying `text` with `attachments`: the embedded one
/// when it passes every check ([`LinkPreview::for_message`]), else none. The message itself is
/// never refused for it.
#[must_use]
pub fn readable_link_preview(
    preview: Option<&LinkPreview>,
    text: &str,
    attachments: &[PreviewAttachment<'_>],
) -> Option<LinkPreview> {
    preview
        .filter(|preview| preview.for_message(text, attachments).is_ok())
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{bounded::BoundedBytes, link_preview::LinkPreviewOutcome};

    fn answer() -> LinkPreviewResponse {
        let mut response =
            LinkPreviewResponse::without_preview([1; 16], LinkPreviewOutcome::PREVIEW);
        response.title = Some(BoundedString::new("A page".to_owned()).unwrap());
        response.site_name = Some(BoundedString::new("Example".to_owned()).unwrap());
        response
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x * 7) as u8, (y * 5) as u8, ((x + y) * 3) as u8])
        });
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgb8(image)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    }

    #[tokio::test]
    async fn an_answer_is_cleaned_and_its_image_re_encoded_as_a_small_jpeg() {
        let mut response = answer();
        response.image = Some(BoundedBytes::new(png(64, 48)).unwrap());
        let outgoing = outgoing_preview("https://example.com/a", response)
            .await
            .unwrap();
        assert_eq!(outgoing.preview.url.as_str(), "https://example.com/a");
        assert_eq!(outgoing.preview.thumbnail, None);
        let thumbnail = outgoing.thumbnail.unwrap();
        assert!(thumbnail.starts_with(&[0xFF, 0xD8, 0xFF]));
        assert!(thumbnail.len() <= LINK_PREVIEW_THUMBNAIL_BYTES);
    }

    /// A host that answers an image larger than a thumbnail gets no thumbnail through: it is
    /// refused by its declared size, before a pixel is decoded.
    #[tokio::test]
    async fn an_answered_image_larger_than_a_thumbnail_is_not_decoded() {
        let mut response = answer();
        response.image = Some(BoundedBytes::new(png(401, 8)).unwrap());
        let outgoing = outgoing_preview("https://example.com/a", response)
            .await
            .unwrap();
        assert_eq!(outgoing.thumbnail, None);
        assert_eq!(
            outgoing.preview.title.as_ref().map(BoundedString::as_str),
            Some("A page")
        );
    }

    #[tokio::test]
    async fn an_image_that_does_not_decode_keeps_the_text_preview_only() {
        let mut response = answer();
        response.image = Some(BoundedBytes::new(b"not an image".to_vec()).unwrap());
        let outgoing = outgoing_preview("https://example.com/a", response)
            .await
            .unwrap();
        assert_eq!(outgoing.thumbnail, None);
        assert_eq!(
            outgoing.preview.title.as_ref().map(BoundedString::as_str),
            Some("A page")
        );
    }

    #[tokio::test]
    async fn no_host_means_no_preview_and_nothing_is_fetched() {
        let endpoint = hub_net::EndpointConfig::new(
            hub_net::IrohSecretKey::from_bytes(&[0x41; 32]),
            hub_net::EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        assert_eq!(
            fetch_outgoing_link_preview(&endpoint, &[], "https://example.com/").await,
            None
        );
        assert_eq!(
            fetch_outgoing_link_preview(&endpoint, &[], "javascript:alert(1)").await,
            None
        );
    }

    #[test]
    fn a_reader_drops_a_preview_whose_url_is_not_in_the_text() {
        let preview =
            LinkPreview::from_parts("https://example.com/a", Some("A"), None, None, None).unwrap();
        assert!(readable_link_preview(Some(&preview), "see https://example.com/a", &[]).is_some());
        assert!(readable_link_preview(Some(&preview), "see https://evil.test/a", &[]).is_none());
        assert!(readable_link_preview(None, "see https://example.com/a", &[]).is_none());
    }
}
