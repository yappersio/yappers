//! Video posters in a DM draft: a draft with files carries the pairs (the DM's even field 36)
//! and a reader takes them from its own files; a pair that would not pass a reader's check, or
//! a DM without files, refuses the poster and leaves the draft as it was.

use hub_app::{DirectMessageDraft, MessageHistoryError};
use hub_core::{
    bounded::BoundedVec,
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    content::ContentFileName,
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DIRECT_MESSAGE_CONTENT_TYPE, DirectMessage,
        DirectMessageAttachment, DirectMessageAttachments, DirectMessageAttachmentsText,
        DirectMessageContentKey, DirectMessageText,
    },
    ids::{CiphertextBlobHash, ContentId, DeviceId},
    link_preview::PreviewAttachment,
    video_poster::{VideoPoster, readable_video_posters},
    wire::{ContentType, WireVersion},
};

fn file(
    seed: u8,
    media_type: &str,
    file_name: &str,
    plaintext_bytes: u64,
) -> DirectMessageAttachment {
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

fn draft(files: Vec<DirectMessageAttachment>) -> DirectMessageDraft {
    DirectMessageDraft {
        content_type: ContentType::new(DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE.to_owned()).unwrap(),
        payload: encode_canonical_body(&DirectMessageAttachments {
            version: WireVersion::new(),
            id_salt: [9; 16],
            reply_to: None,
            text: DirectMessageAttachmentsText::new("my clip".to_owned()).unwrap(),
            attachments: BoundedVec::new(files).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
    }
}

fn pair() -> Vec<VideoPoster> {
    vec![VideoPoster {
        video: 0,
        poster: 1,
    }]
}

fn clip_and_poster() -> Vec<DirectMessageAttachment> {
    vec![
        file(1, "video/mp4", "clip.mp4", 4_000_000),
        file(2, "image/jpeg", "poster.jpg", 20_000),
    ]
}

#[test]
fn a_draft_carries_its_posters_and_a_reader_takes_them_from_its_own_files() {
    let sent = draft(clip_and_poster())
        .with_video_posters(&pair())
        .unwrap();
    let body = decode_canonical_body::<DirectMessageAttachments>(&sent.payload).unwrap();
    assert_eq!(body.id_salt, [9; 16]);
    assert_eq!(body.text.as_str(), "my clip");
    let files: Vec<_> = body
        .attachments
        .as_slice()
        .iter()
        .map(|file| PreviewAttachment {
            media_type: file.media_type.as_str(),
            file_name: file.file_name.as_str(),
            plaintext_bytes: file.plaintext_bytes,
        })
        .collect();
    assert_eq!(
        readable_video_posters(body.ext.video_posters.as_ref(), &files),
        pair()
    );
    // The poster is still one of the message's own files: the reader hides it by the pair.
    assert_eq!(body.attachments.len(), 2);
}

#[test]
fn no_posters_leave_the_draft_as_it_was() {
    let plain = draft(clip_and_poster());
    assert_eq!(
        plain.clone().with_video_posters(&[]).unwrap().payload,
        plain.payload
    );
}

#[test]
fn posters_that_would_not_pass_a_reader_are_refused() {
    let png = vec![
        file(1, "video/mp4", "clip.mp4", 4_000_000),
        file(2, "image/png", "poster.jpg", 20_000),
    ];
    let too_big = vec![
        file(1, "video/mp4", "clip.mp4", 4_000_000),
        file(2, "image/jpeg", "poster.jpg", 48 * 1024 + 1),
    ];
    let not_video = vec![
        file(1, "image/png", "a.png", 1_000),
        file(2, "image/jpeg", "poster.jpg", 20_000),
    ];
    for files in [png, too_big, not_video] {
        assert!(matches!(
            draft(files).with_video_posters(&pair()),
            Err(MessageHistoryError::InvalidVideoPosters)
        ));
    }
    let out_of_range = vec![VideoPoster {
        video: 0,
        poster: 5,
    }];
    assert!(matches!(
        draft(clip_and_poster()).with_video_posters(&out_of_range),
        Err(MessageHistoryError::InvalidVideoPosters)
    ));
    let text_only = DirectMessageDraft {
        content_type: ContentType::new(DIRECT_MESSAGE_CONTENT_TYPE.to_owned()).unwrap(),
        payload: encode_canonical_body(&DirectMessage {
            version: WireVersion::new(),
            id_salt: [9; 16],
            reply_to: None,
            text: DirectMessageText::new("hi".to_owned()).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
    };
    assert!(matches!(
        text_only.with_video_posters(&pair()),
        Err(MessageHistoryError::InvalidVideoPosters)
    ));
}
