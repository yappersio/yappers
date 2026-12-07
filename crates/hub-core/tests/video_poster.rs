//! Sender-made video posters (`hub_core::video_poster`): the pairs (even field 36 of a DM with
//! files' and a channel message's region) round-trip through the codec with and without
//! posters, a reader takes them only when every pair is valid against the message's own
//! attachments, and a message with invalid posters still decodes and shows.

use hub_core::{
    bounded::BoundedVec,
    channel_message_payload::{
        ChannelMessageAttachmentRefs, ChannelMessagePayload, ChannelMessageText,
    },
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    content::ContentFileName,
    direct_message::{
        DirectMessageAttachment, DirectMessageAttachments, DirectMessageAttachmentsText,
        DirectMessageContentKey,
    },
    ids::{CiphertextBlobHash, ContentId, DeviceId},
    link_preview::PreviewAttachment,
    video_poster::*,
    wire::{ContentType, WireVersion},
};

fn file(media_type: &str, file_name: &str, plaintext_bytes: u64) -> DirectMessageAttachment {
    static NEXT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(1);
    let seed = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    DirectMessageAttachment {
        content_id: ContentId::from_bytes([seed; 32]),
        ciphertext_blob_hash: CiphertextBlobHash::from_bytes([seed; 32]),
        ciphertext_bytes: plaintext_bytes + 16,
        plaintext_bytes,
        content_key: DirectMessageContentKey::from_bytes([3; 32]),
        file_name: ContentFileName::new(file_name.to_owned()).unwrap(),
        media_type: ContentType::new(media_type.to_owned()).unwrap(),
        provider_device_id: DeviceId::from_bytes([4; 32]),
        provider_device_generation: 1,
        ext: OpaqueExtensions::default(),
    }
}

fn video() -> DirectMessageAttachment {
    file("video/mp4", "clip.mp4", 5_000_000)
}

fn poster() -> DirectMessageAttachment {
    file(VIDEO_POSTER_MEDIA_TYPE, VIDEO_POSTER_FILE_NAME, 20_000)
}

fn pairs(list: &[(u8, u8)]) -> VideoPosters {
    BoundedVec::new(
        list.iter()
            .map(|&(video, poster)| VideoPoster { video, poster })
            .collect(),
    )
    .unwrap()
}

fn dm(
    files: Vec<DirectMessageAttachment>,
    posters: Option<VideoPosters>,
) -> DirectMessageAttachments {
    let mut value = DirectMessageAttachments {
        version: WireVersion::new(),
        id_salt: [0x5a; 16],
        reply_to: None,
        text: DirectMessageAttachmentsText::new("look".to_owned()).unwrap(),
        attachments: BoundedVec::new(files).unwrap(),
        ext: Default::default(),
    };
    value.ext.video_posters = posters;
    value
}

fn as_preview(files: &[DirectMessageAttachment]) -> Vec<PreviewAttachment<'_>> {
    files
        .iter()
        .map(|file| PreviewAttachment {
            media_type: file.media_type.as_str(),
            file_name: file.file_name.as_str(),
            plaintext_bytes: file.plaintext_bytes,
        })
        .collect()
}

#[test]
fn posters_round_trip_through_a_dm_and_a_channel_message_with_and_without() {
    for posters in [None, Some(pairs(&[(0, 1)]))] {
        let value = dm(vec![video(), poster()], posters);
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(
            decode_canonical_body::<DirectMessageAttachments>(&encoded).unwrap(),
            value
        );
    }
    let without = encode_canonical_body(&dm(vec![video(), poster()], None)).unwrap();
    let with = encode_canonical_body(&dm(vec![video(), poster()], Some(pairs(&[(0, 1)])))).unwrap();
    assert!(with.len() > without.len());

    for posters in [None, Some(pairs(&[(0, 1), (2, 3)]))] {
        let mut payload = ChannelMessagePayload {
            version: WireVersion::new(),
            text: Some(ChannelMessageText::new("look".to_owned()).unwrap()),
            attachments: ChannelMessageAttachmentRefs::new(Vec::new()).unwrap(),
            ext: Default::default(),
        };
        payload.ext.video_posters = posters;
        let encoded = encode_canonical_body(&payload).unwrap();
        assert_eq!(
            decode_canonical_body::<ChannelMessagePayload>(&encoded).unwrap(),
            payload
        );
    }
}

#[test]
fn valid_pairs_are_read_and_a_message_without_pairs_reads_none() {
    let files = [video(), poster(), video(), poster()];
    let preview = as_preview(&files);
    let posters = pairs(&[(0, 1), (2, 3)]);
    assert_eq!(validate_video_posters(posters.as_slice(), &preview), Ok(()));
    assert_eq!(
        readable_video_posters(Some(&posters), &preview),
        posters.as_slice()
    );
    assert!(readable_video_posters(None, &preview).is_empty());
}

#[test]
fn the_validator_rejects_every_bad_pair() {
    let files = [video(), poster()];
    let preview = as_preview(&files);
    let check = |list: &[(u8, u8)], preview: &[PreviewAttachment<'_>]| {
        validate_video_posters(pairs(list).as_slice(), preview)
    };

    assert_eq!(
        check(&[(0, 2)], &preview),
        Err(VideoPosterError::IndexOutOfRange)
    );
    assert_eq!(
        check(&[(9, 1)], &preview),
        Err(VideoPosterError::IndexOutOfRange)
    );

    let not_video = [file("image/png", "a.png", 100), poster()];
    assert_eq!(
        check(&[(0, 1)], &as_preview(&not_video)),
        Err(VideoPosterError::NotAVideo)
    );

    let png_poster = [video(), file("image/png", "poster.jpg", 100)];
    assert_eq!(
        check(&[(0, 1)], &as_preview(&png_poster)),
        Err(VideoPosterError::InvalidPoster)
    );

    let big = [
        video(),
        file(
            VIDEO_POSTER_MEDIA_TYPE,
            VIDEO_POSTER_FILE_NAME,
            VIDEO_POSTER_BYTES as u64 + 1,
        ),
    ];
    assert_eq!(
        check(&[(0, 1)], &as_preview(&big)),
        Err(VideoPosterError::InvalidPoster)
    );
    let empty = [
        video(),
        file(VIDEO_POSTER_MEDIA_TYPE, VIDEO_POSTER_FILE_NAME, 0),
    ];
    assert_eq!(
        check(&[(0, 1)], &as_preview(&empty)),
        Err(VideoPosterError::InvalidPoster)
    );
    let exact = [
        video(),
        file(
            VIDEO_POSTER_MEDIA_TYPE,
            VIDEO_POSTER_FILE_NAME,
            VIDEO_POSTER_BYTES as u64,
        ),
    ];
    assert_eq!(check(&[(0, 1)], &as_preview(&exact)), Ok(()));

    // One poster for two videos, one video named twice, a pair naming one attachment twice.
    let three = [video(), video(), poster()];
    assert_eq!(
        check(&[(0, 2), (1, 2)], &as_preview(&three)),
        Err(VideoPosterError::DuplicateIndex)
    );
    assert_eq!(
        check(&[(0, 2), (0, 2)], &as_preview(&three)),
        Err(VideoPosterError::DuplicateIndex)
    );
    assert_eq!(
        check(&[(0, 0)], &preview),
        Err(VideoPosterError::InvalidPoster)
    );
}

#[test]
fn one_bad_pair_drops_every_poster_and_the_message_still_decodes() {
    let value = dm(
        vec![video(), poster(), video()],
        Some(pairs(&[(0, 1), (2, 7)])),
    );
    let encoded = encode_canonical_body(&value).unwrap();
    let decoded = decode_canonical_body::<DirectMessageAttachments>(&encoded).unwrap();
    assert_eq!(decoded.text.as_str(), "look");
    assert_eq!(decoded.attachments.len(), 3);
    let preview = as_preview(decoded.attachments.as_slice());
    assert!(readable_video_posters(decoded.ext.video_posters.as_ref(), &preview).is_empty());
}

#[test]
fn a_reader_without_the_field_keeps_it_verbatim() {
    #[derive(serde::Serialize, serde::Deserialize)]
    struct OldDm {
        version: WireVersion,
        id_salt: [u8; 16],
        reply_to: Option<hub_core::ids::DeliveryId>,
        text: DirectMessageAttachmentsText,
        attachments: BoundedVec<DirectMessageAttachment, 8>,
        ext: OpaqueExtensions,
    }
    let encoded =
        encode_canonical_body(&dm(vec![video(), poster()], Some(pairs(&[(0, 1)])))).unwrap();
    let old: OldDm = postcard::from_bytes(&encoded).unwrap();
    assert_eq!(old.attachments.len(), 2);
    let fields: Vec<u16> = old.ext.unknown.iter().map(|(field, _)| field).collect();
    assert_eq!(fields, vec![VIDEO_POSTERS_FIELD]);
    assert_eq!(postcard::to_allocvec(&old).unwrap(), encoded);
}
