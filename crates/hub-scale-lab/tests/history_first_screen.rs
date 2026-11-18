//! T12 (design section 7): the bytes, pages and responder index rows a
//! joiner needs before its first message stay flat from 500 to 5,000
//! members. Each size builds one Space with 300 owner messages and asks the
//! responder for the first newest-first page with `since = 0`, the pass an
//! `All` join runs.
//!
//! Opt-in because of the 5,000-member build: `cargo test --release -p
//! hub-scale-lab --test history_first_screen -- --ignored --nocapture`.

use hub_app::lab_support::history_first_page;
use hub_core::{
    codec::encode_canonical_body,
    ids::{RoomChannelId, RoomId},
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_session::{
        RoomScopedFrame, RoomScopedFrameKind, RoomScopedHistoryExt, RoomScopedHistoryPull,
    },
    wire::WireVersion,
};
use hub_scale_lab::{
    LabContext, LabResult,
    space::{SpaceFixture, SpaceSpec},
};

/// The messages every size authors: enough for many segments at A1's
/// 24-operation anchor cadence, so the first page is one segment of many.
const MESSAGES: usize = 300;

/// One size's first-screen cost: pages, encoded bytes and responder index
/// work.
#[derive(Clone, Copy, Debug)]
struct FirstScreen {
    pages: usize,
    bytes: usize,
    index_rows: usize,
}

fn first_screen(members: usize) -> LabResult<FirstScreen> {
    let fixture = SpaceFixture::build(
        &format!("t12-{members}"),
        SpaceSpec {
            members,
            channels: 1,
            messages_per_channel: MESSAGES,
        },
    )?;
    let space = fixture.space()?;
    let channel = space.channels[0];
    let owner = fixture.owner.app()?;
    let reader = fixture.reader.account_id();
    let newest = owner
        .scoped_rooms()
        .messages(
            fixture.owner.signing(),
            space.room_id,
            channel,
            hub_app::ScopedMessagePageRequest {
                before: None,
                limit: 1,
            },
        )
        .lab("read the newest message")?
        .messages
        .first()
        .map(|message| message.created_at_ms)
        .ok_or_else(|| hub_scale_lab::LabError::new("the Space has no message"))?;
    let topic = topic(space.room_id, channel)?;
    let pull = RoomScopedHistoryPull {
        topic,
        since_ms: 0,
        before: None,
        max_ops: 32,
        ext: RoomScopedHistoryExt {
            request_nonce: Some([7; 16]),
            order: Some(1),
            ..Default::default()
        },
    };
    let mut pages = 0;
    let mut bytes = 0;
    let mut index_rows = 0;
    let mut before = None;
    loop {
        let pull = RoomScopedHistoryPull {
            before,
            ..pull.clone()
        };
        let (page, spent) = history_first_page(owner, space.room_id, reader, &pull)
            .map_err(|error| hub_scale_lab::LabError::new(format!("first page: {error}")))?;
        let encoded = encode_canonical_body(&RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::HistoryPage(page.clone()),
        })
        .lab("encode the page")?;
        pages += 1;
        bytes += encoded.len();
        index_rows += spent;
        if page
            .operations
            .as_slice()
            .iter()
            .any(|operation| operation.unsigned.id_body.created_at_ms == newest)
        {
            break;
        }
        before = page.next;
        if before.is_none() || pages > 8 {
            return Err(hub_scale_lab::LabError::new(
                "the newest message was not in the first pages",
            ));
        }
    }
    Ok(FirstScreen {
        pages,
        bytes,
        index_rows,
    })
}

fn topic(room: RoomId, channel: RoomChannelId) -> LabResult<hub_core::ids::RoomScopeId> {
    derive_room_scope_id(&RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::CHANNEL_AUTHORITY,
        room_id: room,
        channel_id: Some(channel),
        subject_account_id: None,
        authority_grant_id: None,
    })
    .lab("derive the channel topic")
}

fn flat(what: &str, small: usize, large: usize) {
    let ratio = (large as f64 + 1.0) / (small as f64 + 1.0);
    assert!(
        ratio <= 1.5,
        "T12 {what} grows from {small} to {large} ({ratio:.2}x)"
    );
}

#[test]
#[ignore = "opt-in T12 big run: 500 and 5,000 members; run it in release, alone"]
fn the_first_message_costs_the_same_from_500_to_5000_members() {
    let small = first_screen(500).unwrap_or_else(|error| panic!("{error}"));
    let large = first_screen(5_000).unwrap_or_else(|error| panic!("{error}"));
    println!(
        "T12 members=500 pages={} bytes={} index_rows={}",
        small.pages, small.bytes, small.index_rows
    );
    println!(
        "T12 members=5000 pages={} bytes={} index_rows={}",
        large.pages, large.bytes, large.index_rows
    );
    flat("pages", small.pages, large.pages);
    flat("bytes", small.bytes, large.bytes);
    flat("index rows", small.index_rows, large.index_rows);
}
