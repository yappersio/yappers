//! W1a: a checkpoint's roots are set roots over its entries (note 25,
//! section 1.2), so entry order and page shape cannot move them.

use super::*;
use hub_core::governance_checkpoint::{CheckpointList, checkpoint_set_root};

#[test]
fn a_checkpoint_state_root_is_the_set_root_of_its_rows() {
    let cast = cast();
    let mut story = Story::new(&cast, 223, member_bits());
    let mut last = story.genesis;
    for index in 1..=8_u8 {
        last = story.invite(0, AccountId::from_bytes([index; 32]), vec![last]);
    }
    let evaluator = evaluate(&story.inputs());
    let digest = evaluator
        .checkpoint_digest_at(story.space(), &[last])
        .expect("the story's records are held");
    let state = evaluator.state();
    let rows = state.canonical_checkpoint_state_entries(None);
    assert_eq!(
        (digest.state_rows, digest.state_root),
        checkpoint_set_root(CheckpointList::State, rows.iter().map(Vec::as_slice))
    );
    let mut reordered = rows;
    reordered.reverse();
    assert_eq!(
        checkpoint_set_root(CheckpointList::State, reordered.iter().map(Vec::as_slice)),
        (digest.state_rows, digest.state_root)
    );
}
