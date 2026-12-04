//! Private link previews: the fetch, the page parsing and the thumbnail behind a mailbox host's
//! link preview service (`hub_core::link_preview`), and the one SSRF-safe way this workspace
//! reaches the web for a link.
//!
//! The sender of a message asks its mailbox host for a link's preview, so neither its nor any
//! reader's address reaches the linked site. The host:
//!
//! - fetches only http and https urls without credentials, connecting only to public addresses
//!   (an address in the url, every address a name resolves to, and every redirect, at most
//!   [`MAX_REDIRECTS`] of them, are checked), with no cookies, proxy or referrer, a generic user
//!   agent, a connect and a whole-request timeout ([`fetch`]);
//! - reads at most [`PAGE_MAX_BYTES`] of an HTML page and at most [`IMAGE_MAX_BYTES`] of an
//!   image, by declared type and, for an image, by its bytes; anything else is refused;
//! - reads only bounded `<meta>` tags and the `<title>` of a page, or a known provider's oEmbed
//!   answer without its `html` ([`parse`]);
//! - re-encodes the page's image as a fresh JPEG thumbnail, transparency flattened and
//!   metadata dropped ([`thumbnail`]);
//! - limits each requester and all requesters together with token buckets, and all of them
//!   with a concurrency cap, answering busy rather than queueing, and counts outcomes only: no
//!   url, host, title or endpoint id is logged or kept ([`service`]). The mailbox serves only
//!   endpoints that authenticated a mailbox session on it lately.

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

pub mod fetch;
pub mod parse;
pub mod service;
pub mod thumbnail;

#[cfg(test)]
mod test_server;

pub use fetch::{
    AllowedAddressResolver, FetchConfig, FetchError, IMAGE_MAX_BYTES, MAX_REDIRECTS, MAX_URL_BYTES,
    PAGE_MAX_BYTES, Page, PageBody, SafeFetcher,
};
pub use parse::PageMetadata;
pub use service::{
    PreviewConfig, PreviewCounters, PreviewLimits, PreviewService, REQUESTER_RUNNING, Requester,
};
pub use thumbnail::{ThumbnailError, encode_thumbnail, reencode_thumbnail};
