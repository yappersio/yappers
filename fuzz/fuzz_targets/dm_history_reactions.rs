#![no_main]
mod bounded;
use hub_core::{
    dm_history::{
        DmHistoryDelete, DmHistoryEdit, DmHistoryHello, DmHistoryMessage, DmHistoryPage,
        DmHistoryReaction, DmHistoryRead, DmHistoryWant,
    },
    room_scoped_reaction::ReactionSetPayload,
};
libfuzzer_sys::fuzz_target!(|data: &[u8]| bounded::input(data, |bytes| {
    bounded::body::<DmHistoryHello>(bytes);
    bounded::body::<DmHistoryWant>(bytes);
    bounded::body::<DmHistoryPage>(bytes);
    // Page decoding traverses every embedded entry's bounded kind/body.
    bounded::body::<DmHistoryMessage>(bytes);
    bounded::body::<DmHistoryEdit>(bytes);
    bounded::body::<DmHistoryDelete>(bytes);
    bounded::body::<DmHistoryRead>(bytes);
    bounded::body::<DmHistoryReaction>(bytes);
    bounded::body::<ReactionSetPayload>(bytes);
}));
