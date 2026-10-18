//! #52: a picker's member search in a Space at the member cap
//! (`MAX_SPACE_MEMBERS`, 3,000 today; the 5k target is the same read) stays
//! a bounded read per keystroke: each page answers within a few
//! milliseconds and holds at most a page of members, whatever the Space's
//! size. The report goes to `target/scale-lab/member-search.md`.
//!
//! `cargo test --release -p hub-scale-lab --test member_search -- --ignored
//! --nocapture`

use std::{collections::BTreeSet, time::Instant};

use hub_core::{
    ids::{AccountId, DeviceId, ManifestId},
    room_member_profile_card::{
        MemberCardExt, RoomMemberProfileCard, RoomMemberProfileCardUnsigned,
    },
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};
use hub_scale_lab::{
    report::write_markdown,
    space::{SpaceFixture, SpaceSpec},
};

const MEMBERS: usize = hub_core::limits::MAX_SPACE_MEMBERS;
const FIRST: [&str; 10] = [
    "Ada", "Berk", "Cem", "Deniz", "Ece", "Mert", "Mia", "Max", "Selin", "Zoe",
];
const LAST: [&str; 10] = [
    "Aksoy", "Brown", "Celik", "Dogan", "Evans", "Martin", "Moore", "Sahin", "Smith", "Yilmaz",
];

fn card(
    room_id: hub_core::ids::RoomId,
    account_id: AccountId,
    name: &str,
) -> RoomMemberProfileCard {
    RoomMemberProfileCard {
        version: WireVersion::new(),
        unsigned: RoomMemberProfileCardUnsigned {
            version: WireVersion::new(),
            room_id,
            account_id,
            manifest_id: ManifestId::from_bytes([1; 32]),
            manifest_generation: 1,
            signer_device_id: DeviceId::from_bytes([1; 32]),
            signer_device_generation: 1,
            signer_public_key: Ed25519PublicKey::from_bytes([1; 32]),
            profile_revision: 1,
            display_name: hub_core::domain::ProfileDisplayName::new(name.to_owned())
                .expect("a display name"),
            issued_at_ms: 1,
            ext: MemberCardExt::default(),
        },
        device_signature: Ed25519Signature::from_bytes([1; 64]),
    }
}

#[test]
#[ignore = "builds a Space at the member cap; run with --ignored in release"]
fn member_search_stays_bounded_in_a_full_space() {
    let fixture = SpaceFixture::build(
        "member-search",
        SpaceSpec {
            members: MEMBERS,
            channels: 1,
            messages_per_channel: 0,
        },
    )
    .unwrap_or_else(|error| panic!("{error}"));
    let space = fixture.spaces[0].room_id;
    let app = fixture.reader.app().expect("the reader runs");
    // The reader holds every generated member's card, as a busy Space's
    // reader does after a while.
    let mut martins = 0;
    for (index, member) in fixture.spaces[0].members.iter().enumerate() {
        let name = format!(
            "{} {} {index}",
            FIRST[index % FIRST.len()],
            LAST[(index / FIRST.len()) % LAST.len()]
        );
        martins += usize::from(name.contains("Martin"));
        app.store()
            .put_room_scoped_member_profile(&card(space, member.account_id(), &name))
            .expect("store a card");
    }
    let rooms = app.scoped_rooms();

    let mut report = format!(
        "# member-search\n\n{MEMBERS} members, one page of at most 50.\n\n\
         | query | page 1 members | page 1 ms |\n|---|---|---|\n"
    );
    // The first read loads the Space's names rows, as its member list does.
    let cold = Instant::now();
    rooms
        .search_space_members(space, "m", None, 50)
        .expect("search");
    report.push_str(&format!(
        "\nFirst read (loads the names): {:?}\n\n",
        cold.elapsed()
    ));
    let mut worst = 0.0_f64;
    for query in [
        "m", "ma", "mar", "mart", "s", "sm", "smi", "zoe y", "2999", "x",
    ] {
        let started = Instant::now();
        let page = rooms
            .search_space_members(space, query, None, 50)
            .expect("search");
        let ms = started.elapsed().as_secs_f64() * 1_000.0;
        worst = worst.max(ms);
        assert!(page.members.len() <= 50);
        report.push_str(&format!(
            "| `{query}` | {} | {ms:.3} |\n",
            page.members.len()
        ));
    }
    // "x" names nobody, "mart" every Martin: paging walks them all once.
    let mut seen = BTreeSet::new();
    let mut after: Option<Vec<u8>> = None;
    let mut pages = 0;
    loop {
        let page = rooms
            .search_space_members(space, "mart", after.as_deref(), 50)
            .expect("search a page");
        pages += 1;
        for member in &page.members {
            assert!(seen.insert(member.account_id), "a member twice");
        }
        match page.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    assert_eq!(seen.len(), martins);
    // A member the list shows by its id prefix is found by it.
    let wanted = fixture.spaces[0].members[17].account_id();
    let prefix: String = wanted.as_bytes()[..3]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let by_id = rooms
        .search_space_members(space, &prefix, None, 50)
        .expect("search by id");
    assert!(
        by_id
            .members
            .iter()
            .any(|member| member.account_id == wanted)
    );
    report.push_str(&format!(
        "\n`mart`: {} members in {pages} pages. Worst page: {worst:.3} ms.\n",
        seen.len()
    ));
    write_markdown("member-search", &report).expect("write the report");
    assert!(worst < 25.0, "a search page took {worst:.3} ms");
}
