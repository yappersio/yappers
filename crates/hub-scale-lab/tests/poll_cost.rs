//! Polls: the 5,000-voter flat-cost test. One poll with 5,000 counted vote
//! states is one definition row, one tally row and 5,000 vote rows; a read
//! of the card is four point reads (the hidden marker, definition, tally and
//! the reader's own vote), never a scan of the voters. Changing one vote
//! moves only its state row, its reverse row and the tally by the difference.
//! The voters list pages 50 at a time on a deliberate click. Deleting the
//! target removes every poll row in bounded pages.
//!
//! The vote rows are seeded through the scale lab's seam
//! (`lab_seed_poll_votes`): they measure storage, tally and render cost and
//! are deliberately not admitted through the signature path.
//!
//! `cargo test --release -p hub-scale-lab --test poll_cost -- --ignored --nocapture`

use std::sync::Arc;

use hub_app::{ScopedMessagePageRequest, ScopedMessageView};
use hub_core::ids::AccountId;
use hub_scale_lab::{
    report::write_markdown,
    space::{SpaceFixture, SpaceSpec},
};

const VOTERS: usize = 5_000;
const PAGE: usize = 64;

fn latest(
    app: &Arc<hub_app::HubApp>,
    signing: &hub_crypto::DeviceKeyBundle,
    room: hub_core::ids::RoomId,
    channel: hub_core::ids::RoomChannelId,
) -> ScopedMessageView {
    app.scoped_rooms()
        .messages(
            signing,
            room,
            channel,
            ScopedMessagePageRequest {
                before: None,
                limit: 1,
            },
        )
        .expect("read the channel")
        .messages
        .pop()
        .expect("one message")
}

#[test]
#[ignore = "scale-lab measurement; run with --ignored in release"]
fn five_thousand_voter_poll_is_flat() {
    let fixture = SpaceFixture::build(
        "poll-cost",
        SpaceSpec {
            members: 2,
            channels: 1,
            messages_per_channel: 1,
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    let room_id = fixture.spaces[0].room_id;
    let channel_id = fixture.spaces[0].channels[0];
    let owner_app = Arc::clone(fixture.owner.app().expect("the owner runs"));
    let signing = Arc::clone(fixture.owner.signing());
    let clock = &fixture.clock;
    let sent = owner_app
        .scoped_rooms()
        .create_poll(
            &signing,
            room_id,
            channel_id,
            "Which one?",
            &["Alpha".to_owned(), "Beta".to_owned(), "Gamma".to_owned()],
            false,
            true,
            None,
            clock.now(),
        )
        .expect("create the poll");
    let voters: Vec<AccountId> = (0..VOTERS)
        .map(|index| {
            let mut id = [0_u8; 32];
            id[..8].copy_from_slice(&(index as u64 + 1).to_be_bytes());
            AccountId::from_bytes(id)
        })
        .collect();
    let seeded_at = std::time::Instant::now();
    let seeded = owner_app
        .scoped_rooms()
        .lab_seed_poll_votes(
            room_id,
            channel_id,
            sent.operation_id,
            &voters,
            1,
            clock.now(),
        )
        .expect("seed the votes");
    let seed_ms = seeded_at.elapsed().as_millis();
    assert_eq!(seeded, VOTERS);
    assert_eq!(
        owner_app
            .scoped_rooms()
            .lab_poll_rows(room_id, channel_id, sent.operation_id)
            .expect("row counts"),
        (VOTERS, 1, 1, 0),
        "one definition, one tally and one vote row per voter"
    );

    let poll = latest(&owner_app, &signing, room_id, channel_id)
        .poll
        .expect("the card");
    assert_eq!(poll.question, "Which one?");
    assert_eq!(poll.total_votes, VOTERS as u32);
    assert_eq!(poll.options[0].count, VOTERS as u32);
    assert_eq!(poll.options[1].count, 0);
    assert_eq!(poll.options[2].count, 0);

    // The render path: a marked message whose card shows costs four point
    // reads on this device -- the hidden marker, definition, tally and the
    // reader's own vote -- however many voters exist.
    hub_app::lab_support::poll_view_reads_reset();
    let _ = latest(&owner_app, &signing, room_id, channel_id);
    let reads = hub_app::lab_support::poll_view_reads();
    assert!(
        reads <= 4,
        "a card render made {reads} point reads, not four"
    );

    let page = owner_app
        .scoped_rooms()
        .lab_poll_vote_page(room_id, channel_id, sent.operation_id, PAGE)
        .expect("one vote page");
    assert_eq!(page.len(), PAGE);
    let wire_page: usize = page
        .iter()
        .map(|vote| postcard::to_allocvec(vote).map_or(0, |bytes| bytes.len()))
        .sum();
    let wire_vote = wire_page as f64 / PAGE as f64;

    let voters_page = owner_app
        .scoped_rooms()
        .poll_voters(room_id, channel_id, sent.message_id, 0, None, 50)
        .expect("page the voters");
    assert_eq!(voters_page.voters.len(), 50);
    assert!(voters_page.next.is_some(), "5,000 voters have more pages");
    let empty_page = owner_app
        .scoped_rooms()
        .poll_voters(room_id, channel_id, sent.message_id, 2, None, 50)
        .expect("page an option nobody chose");
    assert!(empty_page.voters.is_empty());

    // One changed vote moves the tally by exactly its difference.
    owner_app
        .scoped_rooms()
        .lab_seed_poll_votes(
            room_id,
            channel_id,
            sent.operation_id,
            &voters[..1],
            2,
            clock.now(),
        )
        .expect("change one vote");
    let changed = latest(&owner_app, &signing, room_id, channel_id)
        .poll
        .expect("the changed card");
    assert_eq!(changed.total_votes, VOTERS as u32);
    assert_eq!(changed.options[0].count, VOTERS as u32 - 1);
    assert_eq!(changed.options[1].count, 1);
    assert_eq!(
        owner_app
            .scoped_rooms()
            .lab_poll_rows(room_id, channel_id, sent.operation_id)
            .expect("row counts after a change"),
        (VOTERS, 1, 1, 0),
        "a change reuses its vote row"
    );

    owner_app
        .scoped_rooms()
        .lab_drop_poll(room_id, channel_id, sent.operation_id)
        .expect("drop the poll");
    assert_eq!(
        owner_app
            .scoped_rooms()
            .lab_poll_rows(room_id, channel_id, sent.operation_id)
            .expect("row counts after the drop"),
        (0, 0, 0, 0),
        "the target's poll rows are gone"
    );

    let pages = VOTERS.div_ceil(PAGE);
    let report = format!(
        "# poll-cost (5,000 voters)\n\n\
         | measure | value |\n|---|---|\n\
         | counted votes | {VOTERS} |\n\
         | rows written to seed | {}, one transaction |\n\
         | seed time | {seed_ms} ms |\n\
         | stored rows | {VOTERS} vote rows + 1 definition + 1 tally + {VOTERS} reverse rows |\n\
         | card render store reads | {reads} point reads |\n\
         | one vote page | {PAGE} votes, {wire_page} bytes |\n\
         | sent bytes per vote (postcard) | {wire_vote:.0} |\n\
         | catch-up pages for 5,000 voters | {pages} |\n\
         | voters page | 50 names, more available |\n\
         | one changed vote | 1 state row, 1 reverse row, 1 tally row |\n\
         | rows after the target is dropped | 0 |\n\n\
         The definition is one per poll, never per voter; the tally is one row.\n\
         A card read is flat in the member count: the hidden marker, definition,\n\
         tally and the reader's own vote.\n",
        VOTERS + 2 * VOTERS,
    );
    write_markdown("poll-cost", &report).expect("write the report");
    println!("{report}");
}
