//! review hunt D2: a chain of revocation cutoff records, each naming the one
//! before, is refused link by link without recursing once per link, joins
//! no cut component, and evaluates in near-linear time.
use super::*;

/// MEMBER leaves, records its leave in a channel, then signs `links` more
/// records there, each naming the previous record. Returns the story, the
/// leave's own record and the chain.
fn chain(cast: &[Author], links: usize) -> (Story<'_>, RoomOperationId, Vec<RoomOperationId>) {
    let mut story = Story::new(cast, 9701, member_bits());
    let (member, _) = join_both(&mut story);
    let (channel, created) = story.create_channel(0);
    let leave = story.deny(
        2,
        RoomScopedDenialKind::MEMBER_LEFT,
        MEMBER,
        Some(member),
        vec![member],
    );
    let own = story.record(2, channel, leave, MEMBER, vec![created]);
    let mut previous = own;
    let mut links_made = Vec::with_capacity(links);
    for _ in 0..links {
        previous = story.record(2, channel, previous, MEMBER, vec![previous]);
        links_made.push(previous);
    }
    (story, own, links_made)
}

#[test]
fn a_chain_of_records_naming_records_is_refused_in_near_linear_time() {
    let cast = cast();
    let mut timings = Vec::new();
    for links in [300, 1_200] {
        let (story, own, links_made) = chain(&cast, links);
        let inputs = story.inputs();
        let started = std::time::Instant::now();
        let evaluator = evaluate(&inputs);
        timings.push(started.elapsed());
        assert_eq!(verdict(&evaluator, own), GovernanceVerdict::Effective);
        for link in &links_made {
            assert!(!verdict(&evaluator, *link).is_admitted(), "{link:?}");
            assert_eq!(evaluator.cut_component_size(*link), 1);
        }
    }
    eprintln!("D2 cutoff chain evaluation, 300 and 1200 links: {timings:?}");
    // Four times the links: well under the sixteen times a quadratic pass
    // would take.
    assert!(
        timings[1] < timings[0] * 8,
        "evaluation grew superlinearly: {timings:?}"
    );
}
