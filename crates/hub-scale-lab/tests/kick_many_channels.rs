//! Review finding 1: a kick in a Space at the member cap with 64 channels
//! once always failed with `LossBatchTooLarge` after sealing every key. It
//! now commits within its bound, counted before sealing, and rotates the
//! channels left over in batches of their own. The timing goes to
//! `target/scale-lab/kick-many-channels.md`.
//!
//! `cargo test --release -p hub-scale-lab --test kick_many_channels -- --ignored --nocapture`

use std::time::Instant;

use hub_scale_lab::{
    report::write_markdown,
    space::{SpaceFixture, SpaceSpec},
};

const CHANNELS: usize = 64;

#[test]
#[ignore = "builds a Space at the member cap with 64 channels; run with --ignored in release"]
fn a_kick_in_a_64_channel_space_at_the_cap_commits() {
    let members = hub_core::limits::MAX_SPACE_MEMBERS;
    let fixture = SpaceFixture::build(
        "kick-many-channels",
        SpaceSpec {
            members,
            channels: CHANNELS,
            messages_per_channel: 0,
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    let room_id = fixture.spaces[0].room_id;
    let subject = fixture.spaces[0].members[0].account_id();
    let channels = fixture.spaces[0].channels.clone();
    let app = fixture.owner.app().expect("the owner runs").clone();
    let signing = std::sync::Arc::clone(fixture.owner.signing());
    let rooms = app.scoped_rooms();
    let started = Instant::now();
    rooms
        .kick_member(&signing, room_id, subject, fixture.clock.now())
        .expect("the kick commits");
    let kick = started.elapsed();
    // Every channel was rotated: a send finds nothing left to rotate.
    let started = Instant::now();
    for channel_id in &channels {
        rooms
            .send_text(&signing, room_id, *channel_id, "after", fixture.clock.now())
            .expect("send after the kick");
    }
    let sends = started.elapsed();
    let report = format!(
        "# kick-many-channels\n\n{members} members, {} channels, built in {:.0} s.\n\n\
         | step | seconds |\n|---|---|\n| kick with every rotation | {:.2} |\n\
         | one send in every channel after it | {:.2} |\n",
        channels.len(),
        fixture.build_time.as_secs_f64(),
        kick.as_secs_f64(),
        sends.as_secs_f64(),
    );
    write_markdown("kick-many-channels", &report).expect("write the report");
}
