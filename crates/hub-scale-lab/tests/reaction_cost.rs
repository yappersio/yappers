//! #51: what one Space reaction toggle costs, stored on a reader and sent
//! to it. The owner reacts and un-reacts on one message, alternately; each
//! toggle's latest-state record is handed to the reader as a session's
//! `ReactionStates` frame would carry it. The report goes to
//! `target/scale-lab/reaction-cost.md`.
//!
//! Baseline before #51 (lane reactions, same run): 8 rows, 2,842 B stored
//! and 1,802 B sent per toggle.
//!
//! `cargo test --release -p hub-scale-lab --test reaction_cost -- --ignored --nocapture`

use std::sync::Arc;

use hub_app::{ScopedMessagePageRequest, ScopedMessageView};
use hub_scale_lab::{
    measure::measure_events,
    report::write_markdown,
    space::{self, SpaceFixture, SpaceSpec},
};

const TOGGLES: usize = 20;
/// A 5k-member Space's realistic day (design note section 2): 2,000
/// messages, half of them reacted to by one account, plus 20% removals.
const STATES_PER_DAY: usize = 1_000;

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
fn reaction_toggles_cost() {
    let mut fixture = SpaceFixture::build(
        "reaction-cost",
        SpaceSpec {
            members: 50,
            channels: 1,
            messages_per_channel: 1,
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    let authorities = fixture.authorities();
    let room_id = fixture.spaces[0].room_id;
    let channel_id = fixture.spaces[0].channels[0];
    let reader_account = fixture.spaces[0].authorities[1].account_id();
    let owner_app = Arc::clone(fixture.owner.app().expect("the owner runs"));
    let signing = Arc::clone(fixture.owner.signing());
    let reader_signing = Arc::clone(fixture.reader.signing());
    let message = latest(&owner_app, &signing, room_id, channel_id);
    let clock = &fixture.clock;
    let mut wire = Vec::new();
    let mut operations = 0;
    let cost = measure_events(
        &mut fixture.reader,
        &authorities,
        "toggle".to_owned(),
        TOGGLES,
        |reader_app, index| {
            owner_app
                .scoped_rooms()
                .set_reaction(
                    &signing,
                    room_id,
                    channel_id,
                    message.message_id,
                    "👍",
                    index % 2 == 0,
                    clock.now(),
                )
                .expect("toggle a reaction");
            // A toggle authors no lane operation any more.
            operations += space::missing(&owner_app, reader_app, room_id)?.len();
            let states = owner_app
                .scoped_rooms()
                .reaction_states_for(
                    room_id,
                    channel_id,
                    reader_account,
                    &[message.create_operation_id],
                    (None, 1),
                )
                .expect("read the owner's states");
            wire.push(
                states
                    .iter()
                    .map(|state| postcard::to_allocvec(state).map_or(0, |bytes| bytes.len()))
                    .sum::<usize>(),
            );
            let taken = reader_app
                .scoped_rooms()
                .receive_reaction_states(room_id, states)
                .expect("the reader takes the state");
            assert_eq!(taken.len(), 1, "every toggle is a newer state");
            // A read derives the state's chip, as the worker would.
            let seen = latest(reader_app, &reader_signing, room_id, channel_id);
            assert_eq!(seen.reactions.len(), usize::from(index % 2 == 0));
            Ok(std::time::Duration::ZERO.into())
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(operations, 0, "no lane operation travels");
    let wire_mean = wire.iter().sum::<usize>() as f64 / wire.len() as f64;
    let stored_total = cost.stored_bytes_per_event * TOGGLES as f64;
    let join_7_days = wire_mean * (STATES_PER_DAY * 7) as f64;
    let mut report = format!(
        "# reaction-cost (#51 latest-state)\n\n{TOGGLES} toggles (add, remove, ...) of one emoji on one message, \
         handed to a reader as states.\n\n\
         | measure | value |\n|---|---|\n| lane operations sent | {operations} |\n\
         | rows stored per toggle | {:.2} |\n| bytes stored per toggle (logical) | {:.0} |\n\
         | bytes stored for all {TOGGLES} toggles (one (target, reactor)) | {stored_total:.0} |\n\
         | file bytes per toggle | {:.0} |\n| bytes sent per toggle (one state) | {wire_mean:.0} |\n\
         | 7-day join at {STATES_PER_DAY} states/day | {:.2} MB |\n\nTables:\n",
        cost.rows_per_event,
        cost.stored_bytes_per_event,
        cost.file_bytes_per_event,
        join_7_days / 1_000_000.0,
    );
    for table in &cost.tables {
        report.push_str(&format!("- {table:?}\n"));
    }
    write_markdown("reaction-cost", &report).expect("write the report");
    println!("{report}");
}
