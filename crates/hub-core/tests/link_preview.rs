//! Private link previews (`hub_core::link_preview`): the embedded preview (even field 34 of a
//! DM's, a DM with files' and a channel message's region) round-trips through the codec, an
//! older reader keeps it verbatim and shows the message alone, a reader drops a preview whose
//! url is not in the text or whose thumbnail names no JPEG attachment, and every text is cleaned
//! and cut to its bound. The proxy's request and answer match their golden bytes.

use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    channel_message_payload::{
        ChannelMessageAttachmentRefs, ChannelMessagePayload, ChannelMessageText,
    },
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    content::ContentFileName,
    direct_message::{
        DirectMessage, DirectMessageAttachment, DirectMessageAttachments,
        DirectMessageAttachmentsText, DirectMessageContentKey, DirectMessageExt, DirectMessageText,
    },
    ids::{CiphertextBlobHash, ContentId, DeviceId},
    link_preview::*,
    wire::{ContentType, WireVersion},
};

const URL: &str = "https://example.com/post?id=7";

fn vector(name: &str) -> Vec<u8> {
    let source = include_str!("../../../testdata/wire-v1/link-preview-vectors.txt");
    let hex = source
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap_or_else(|| panic!("no vector {name}"));
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn preview(thumbnail: Option<u8>) -> LinkPreview {
    LinkPreview::from_parts(
        URL,
        Some("A post"),
        Some("What it says"),
        Some("Example"),
        thumbnail,
    )
    .unwrap()
}

fn dm() -> DirectMessage {
    DirectMessage {
        version: WireVersion::new(),
        id_salt: [0x5a; 16],
        reply_to: None,
        text: DirectMessageText::new(format!("look {URL}")).unwrap(),
        ext: DirectMessageExt {
            link_preview: Some(preview(None)),
            ..Default::default()
        },
    }
}

fn thumbnail_file() -> DirectMessageAttachment {
    DirectMessageAttachment {
        content_id: ContentId::from_bytes([1; 32]),
        ciphertext_blob_hash: CiphertextBlobHash::from_bytes([2; 32]),
        ciphertext_bytes: 2_000,
        plaintext_bytes: 1_000,
        content_key: DirectMessageContentKey::from_bytes([3; 32]),
        file_name: ContentFileName::new(LINK_PREVIEW_THUMBNAIL_FILE_NAME.to_owned()).unwrap(),
        media_type: ContentType::new(LINK_PREVIEW_THUMBNAIL_MEDIA_TYPE.to_owned()).unwrap(),
        provider_device_id: DeviceId::from_bytes([4; 32]),
        provider_device_generation: 1,
        ext: OpaqueExtensions::default(),
    }
}

fn dm_with_thumbnail() -> DirectMessageAttachments {
    let mut value = DirectMessageAttachments {
        version: WireVersion::new(),
        id_salt: [0x5a; 16],
        reply_to: None,
        text: DirectMessageAttachmentsText::new(format!("look {URL}")).unwrap(),
        attachments: BoundedVec::new(vec![thumbnail_file()]).unwrap(),
        ext: Default::default(),
    };
    value.ext.link_preview = Some(preview(Some(0)));
    value
}

fn channel_message() -> ChannelMessagePayload {
    let mut payload = ChannelMessagePayload {
        version: WireVersion::new(),
        text: Some(ChannelMessageText::new(format!("look {URL}")).unwrap()),
        attachments: ChannelMessageAttachmentRefs::new(Vec::new()).unwrap(),
        ext: Default::default(),
    };
    payload.ext.link_preview = Some(preview(None));
    payload
}

fn request() -> LinkPreviewRequest {
    LinkPreviewRequest {
        version: WireVersion::new(),
        request_id: [9; 16],
        url: BoundedString::new(URL.to_owned()).unwrap(),
        ext: OpaqueExtensions::default(),
    }
}

fn response() -> LinkPreviewResponse {
    let mut answer = LinkPreviewResponse::without_preview([9; 16], LinkPreviewOutcome::PREVIEW);
    answer.title = Some(BoundedString::new("A post".to_owned()).unwrap());
    answer.site_name = Some(BoundedString::new("Example".to_owned()).unwrap());
    answer.image = Some(BoundedBytes::new(b"\xff\xd8\xff\xe0\x00\x10JFIF\x00".to_vec()).unwrap());
    answer
}

#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_link_preview_vectors() {
    println!("dm={}", hex(&encode_canonical_body(&dm()).unwrap()));
    println!(
        "dm.attachments={}",
        hex(&encode_canonical_body(&dm_with_thumbnail()).unwrap())
    );
    println!(
        "channel={}",
        hex(&encode_canonical_body(&channel_message()).unwrap())
    );
    println!(
        "request={}",
        hex(&encode_canonical_body(&request()).unwrap())
    );
    println!(
        "response={}",
        hex(&encode_canonical_body(&response()).unwrap())
    );
}

/// Each carrier and the proxy's frames match their golden bytes and read back as written.
#[test]
fn embedded_previews_and_proxy_frames_round_trip_through_the_codec() {
    let encoded = encode_canonical_body(&dm()).unwrap();
    assert_eq!(encoded, vector("dm"));
    assert_eq!(
        decode_canonical_body::<DirectMessage>(&encoded).unwrap(),
        dm()
    );

    let encoded = encode_canonical_body(&dm_with_thumbnail()).unwrap();
    assert_eq!(encoded, vector("dm.attachments"));
    assert_eq!(
        decode_canonical_body::<DirectMessageAttachments>(&encoded).unwrap(),
        dm_with_thumbnail()
    );

    let encoded = encode_canonical_body(&channel_message()).unwrap();
    assert_eq!(encoded, vector("channel"));
    assert_eq!(
        decode_canonical_body::<ChannelMessagePayload>(&encoded).unwrap(),
        channel_message()
    );

    let encoded = encode_canonical_body(&request()).unwrap();
    assert_eq!(encoded, vector("request"));
    assert_eq!(
        decode_canonical_body::<LinkPreviewRequest>(&encoded).unwrap(),
        request()
    );
    let encoded = encode_canonical_body(&response()).unwrap();
    assert_eq!(encoded, vector("response"));
    assert_eq!(
        decode_canonical_body::<LinkPreviewResponse>(&encoded).unwrap(),
        response()
    );
}

/// An older reader (a region that knows no field 34) decodes the message, keeps the preview
/// as an unknown ignorable field and re-encodes it byte for byte.
#[test]
fn a_reader_without_the_field_keeps_the_preview_and_shows_the_text() {
    #[derive(serde::Serialize, serde::Deserialize)]
    struct OldDm {
        version: WireVersion,
        id_salt: [u8; 16],
        reply_to: Option<hub_core::ids::DeliveryId>,
        text: DirectMessageText,
        ext: OpaqueExtensions,
    }
    let encoded = encode_canonical_body(&dm()).unwrap();
    let old: OldDm = postcard::from_bytes(&encoded).unwrap();
    assert_eq!(old.text.as_str(), format!("look {URL}"));
    let fields: Vec<u16> = old.ext.unknown.iter().map(|(field, _)| field).collect();
    assert_eq!(fields, vec![LINK_PREVIEW_FIELD]);
    assert_eq!(postcard::to_allocvec(&old).unwrap(), encoded);
}

/// The largest preview fits the DM region beside the other fields, under about 1 KB.
#[test]
fn the_largest_preview_stays_near_one_kilobyte_and_fits_a_dm() {
    let full = LinkPreview {
        url: BoundedString::new(format!(
            "https://{}",
            "a".repeat(LINK_PREVIEW_URL_BYTES - 8)
        ))
        .unwrap(),
        title: Some(BoundedString::new("t".repeat(LINK_PREVIEW_TITLE_BYTES)).unwrap()),
        description: Some(BoundedString::new("d".repeat(LINK_PREVIEW_DESCRIPTION_BYTES)).unwrap()),
        site_name: Some(BoundedString::new("s".repeat(LINK_PREVIEW_SITE_NAME_BYTES)).unwrap()),
        thumbnail: Some(255),
    };
    let bytes = postcard::to_allocvec(&full).unwrap();
    assert_eq!(bytes.len(), LINK_PREVIEW_ENCODED_BYTES);
    assert!(bytes.len() <= 1_000);
    let mut message = dm();
    message.text = DirectMessageText::new(full.url.as_str().to_owned()).unwrap();
    message.ext.link_preview = Some(full);
    message.ext.forwarded = Some(());
    let encoded = encode_canonical_body(&message).unwrap();
    assert!(decode_canonical_body::<DirectMessage>(&encoded).is_ok());
}

/// The url a card shows must be one written in the message; any other drops the preview.
#[test]
fn a_preview_whose_url_is_not_in_the_text_is_dropped() {
    let preview = preview(None);
    assert_eq!(preview.for_message(&format!("see {URL}"), &[]), Ok(()));
    assert_eq!(preview.for_message(&format!("see <{URL}>"), &[]), Ok(()));
    assert_eq!(preview.for_message(&format!("({URL}), ok"), &[]), Ok(()));
    for text in [
        "see https://example.com/post?id=8",
        "see https://example.com/post?id=7x",
        "see xhttps://example.com/post?id=7",
        "no link at all",
        "",
    ] {
        assert_eq!(
            preview.for_message(text, &[]),
            Err(LinkPreviewError::UrlNotInText),
            "{text}"
        );
    }
}

fn file(
    media_type: &'static str,
    file_name: &'static str,
    plaintext_bytes: u64,
) -> PreviewAttachment<'static> {
    PreviewAttachment {
        media_type,
        file_name,
        plaintext_bytes,
    }
}

#[test]
fn a_thumbnail_must_name_a_jpeg_attachment_of_the_message() {
    let text = format!("see {URL}");
    let with = preview(Some(0));
    let thumbnail = file("image/jpeg", LINK_PREVIEW_THUMBNAIL_FILE_NAME, 20_000);
    assert_eq!(with.for_message(&text, &[thumbnail]), Ok(()));
    assert_eq!(
        with.for_message(&text, &[]),
        Err(LinkPreviewError::InvalidThumbnail)
    );
    assert_eq!(
        with.for_message(
            &text,
            &[file("image/webp", LINK_PREVIEW_THUMBNAIL_FILE_NAME, 20_000)]
        ),
        Err(LinkPreviewError::InvalidThumbnail)
    );
    assert_eq!(
        preview(Some(1)).for_message(&text, &[thumbnail]),
        Err(LinkPreviewError::InvalidThumbnail)
    );
}

/// Review MEDIA-M2: the thumbnail's bounds hold on receive, so every client agrees which
/// previews are valid and no sender can hide a file behind a preview card.
#[test]
fn a_thumbnail_past_its_bounds_or_under_another_name_is_refused_on_receive() {
    let text = format!("see {URL}");
    let with = preview(Some(0));
    let limit = LINK_PREVIEW_THUMBNAIL_BYTES as u64;
    assert_eq!(
        with.for_message(
            &text,
            &[file("image/jpeg", LINK_PREVIEW_THUMBNAIL_FILE_NAME, limit)]
        ),
        Ok(())
    );
    for refused in [
        file("image/jpeg", LINK_PREVIEW_THUMBNAIL_FILE_NAME, limit + 1),
        file(
            "image/jpeg",
            LINK_PREVIEW_THUMBNAIL_FILE_NAME,
            5 * 1024 * 1024,
        ),
        file("image/jpeg", LINK_PREVIEW_THUMBNAIL_FILE_NAME, 0),
        file("image/jpeg", "holiday.jpg", 20_000),
    ] {
        assert_eq!(
            with.for_message(&text, &[refused]),
            Err(LinkPreviewError::InvalidThumbnail),
            "{refused:?}"
        );
    }
}

/// A sender-written preview is checked again: a dirty text or a bad url drops it.
#[test]
fn a_preview_with_unclean_text_or_a_bad_url_is_refused() {
    let mut dirty = preview(None);
    dirty.title = Some(BoundedString::new("evil\u{202e}gnp.exe".to_owned()).unwrap());
    assert_eq!(dirty.validate_shape(), Err(LinkPreviewError::InvalidText));
    dirty.title = Some(BoundedString::new(" padded ".to_owned()).unwrap());
    assert_eq!(dirty.validate_shape(), Err(LinkPreviewError::InvalidText));
    dirty.title = Some(BoundedString::new("line\nbreak".to_owned()).unwrap());
    assert_eq!(dirty.validate_shape(), Err(LinkPreviewError::InvalidText));
    for url in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "https://user:pw@example.com/",
        "https:///path",
        "https://exa mple.com",
        "ftp://example.com",
    ] {
        assert!(!preview_url_is_valid(url), "{url}");
        assert_eq!(
            LinkPreview::from_parts(url, Some("t"), None, None, None),
            Err(LinkPreviewError::InvalidUrl)
        );
    }
    assert_eq!(
        LinkPreview::from_parts(URL, Some("  \u{200b} "), None, Some("Example"), None),
        Err(LinkPreviewError::Empty)
    );
}

#[test]
fn texts_are_cleaned_and_cut_at_a_character_boundary() {
    assert_eq!(
        clean_preview_text("  Hello\n\t  world\u{202e}! ", 64).as_deref(),
        Some("Hello world!")
    );
    assert_eq!(clean_preview_text(" \u{200b}\n", 64), None);
    assert_eq!(
        clean_preview_text("a\u{00ad}b\u{034f}c\u{061c}d\u{180e}e", 64).as_deref(),
        Some("abcde")
    );
    let cut = clean_preview_text(&"\u{e7}".repeat(200), LINK_PREVIEW_TITLE_BYTES).unwrap();
    assert!(cut.len() <= LINK_PREVIEW_TITLE_BYTES);
    assert!(cut.ends_with('\u{2026}'));
    assert!(is_clean_preview_text(&cut));
    let built = LinkPreview::from_parts(
        URL,
        Some(&"word ".repeat(200)),
        Some(&"x".repeat(5_000)),
        Some(&"s".repeat(500)),
        None,
    )
    .unwrap();
    assert!(built.title.unwrap().len() <= LINK_PREVIEW_TITLE_BYTES);
    assert!(built.description.unwrap().len() <= LINK_PREVIEW_DESCRIPTION_BYTES);
    assert!(built.site_name.unwrap().len() <= LINK_PREVIEW_SITE_NAME_BYTES);
}

#[test]
fn the_sender_previews_the_first_plain_link_of_its_text() {
    assert_eq!(first_previewable_url(&format!("look {URL}.")), Some(URL));
    assert_eq!(
        first_previewable_url("(https://en.wikipedia.org/wiki/Rust_(language))"),
        Some("https://en.wikipedia.org/wiki/Rust_(language)")
    );
    assert_eq!(first_previewable_url(&format!("<{URL}> only")), None);
    assert_eq!(first_previewable_url("ftp://x.test and words"), None);
    assert_eq!(first_previewable_url("no links"), None);
}

/// RT-1: the app's own share links and one-time links are never asked of a preview service.
#[test]
fn own_share_links_and_token_links_are_never_previewed() {
    for private in [
        "https://yapp.contact/#friendcode",
        "https://yapp.contact/space#spacecode",
        "https://YAPP.contact/space#spacecode",
        "https://yappers.io/#lookupcode",
        "https://www.yappers.io/#lookupcode",
        "https://join.yapp.contact/x",
        "https://example.com/open?c=yapjoin1abc",
        "https://example.com/open?c=yapinvite1abc",
        "https://example.com/yappers:abc",
        "https://accounts.example.com/reset?token=SECRET#state",
        "https://example.com/a?Access_Token=SECRET",
        "https://example.com/a?x=1&X-Amz-Signature=abc",
        "https://example.com/Password/new",
        "https://example.com/verify-email/abc",
        "https://example.com/auth/callback",
    ] {
        assert!(is_private_link(private), "{private}");
        assert_eq!(first_previewable_url(private), None, "{private}");
        assert_eq!(
            first_previewable_url(&format!("{private} then {URL}")),
            Some(URL),
            "{private}"
        );
    }
}

/// An ordinary link keeps its preview, and the fragment never goes to the service.
#[test]
fn an_ordinary_link_is_previewed_without_its_fragment() {
    let link = "https://example.com/a?b=1#frag";
    assert_eq!(first_previewable_url(link), Some(link));
    assert_eq!(preview_request_url(link), "https://example.com/a?b=1");
    assert_eq!(preview_request_url(URL), URL);
    let wiki = "https://en.wikipedia.org/wiki/Rust_(language)";
    assert!(!is_private_link(wiki));
    assert_eq!(first_previewable_url(wiki), Some(wiki));
}

/// A refusal carries nothing but its outcome.
#[test]
fn a_refusal_carries_no_preview() {
    let mut refusal = response();
    refusal.outcome = LinkPreviewOutcome::REFUSED;
    assert!(encode_canonical_body(&refusal).is_err());
    let clean = LinkPreviewResponse::without_preview([9; 16], LinkPreviewOutcome::REFUSED);
    assert!(encode_canonical_body(&clean).is_ok());
}
