//! #51 baseline: what one Space reaction toggle costs today, stored on a
//! reader and sent to it. The owner reacts and un-reacts on one message,
//! alternately; each toggle's operations and objects are imported on the
//! reader. The report goes to `target/scale-lab/reaction-cost.md`.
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

fn latest(app: &Arc<hub_app::HubApp>, signing: &hub_crypto::DeviceKeyBundle, room: hub_core::ids::RoomId, channel: hub_core::ids::RoomChannelId) -> ScopedMessageView {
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
    let owner_app = Arc::clone(fixture.owner.app().expect("the owner runs"));
    let signing = Arc::clone(fixture.owner.signing());
    let message = latest(&owner_app, &signing, room_id, channel_id);
    let clock = &fixture.clock;
    let mut wire = Vec::new();
    let cost = measure_events(&mut fixture.reader, &authorities, "toggle".to_owned(), TOGGLES, |reader_app, index| {
        owner_app
            .scoped_rooms()
            .set_reaction(&signing, room_id, channel_id, message.message_id, "👍", index % 2 == 0, clock.now())
            .expect("toggle a reaction");
        let delta = space::missing(&owner_app, reader_app, room_id)?;
        let bytes: usize = delta
            .iter()
            .map(|(operation, object)| {
                postcard::to_allocvec(operation).map_or(0, |bytes| bytes.len())
                    + object.as_ref().map_or(0, |object| {
                        object.ciphertext.len()
                            + postcard::to_allocvec(&object.commitment).map_or(0, |bytes| bytes.len())
                    })
            })
            .sum();
        wire.push(bytes);
        space::import(reader_app, room_id, delta)?;
        Ok(std::time::Duration::ZERO.into())
    })
    .unwrap_or_else(|error| panic!("{error}"));
    let wire_mean = wire.iter().sum::<usize>() as f64 / wire.len() as f64;
    let mut report = format!(
        "# reaction-cost\n\n{TOGGLES} toggles (add, remove, ...) of one emoji on one message, imported on a reader.\n\n\
         | per toggle | value |\n|---|---|\n| rows stored | {:.1} |\n| bytes stored (logical) | {:.0} |\n\
         | file bytes | {:.0} |\n| bytes sent (op + object) | {wire_mean:.0} |\n\nTables:\n",
        cost.rows_per_event, cost.stored_bytes_per_event, cost.file_bytes_per_event,
    );
    for table in &cost.tables {
        report.push_str(&format!("- {table:?}\n"));
    }
    write_markdown("reaction-cost", &report).expect("write the report");
}
