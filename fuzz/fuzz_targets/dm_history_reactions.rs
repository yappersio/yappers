#![no_main]
mod bounded;
use hub_core::{
    channel_reaction::ChannelReactionPayload,
    dm_history::{
        DmHistoryClear, DmHistoryDelete, DmHistoryEdit, DmHistoryHello, DmHistoryMessage,
        DmHistoryPage, DmHistoryRead, DmHistoryWant,
    },
};
libfuzzer_sys::fuzz_target!(|data: &[u8]| bounded::input(data, |bytes| {
    bounded::body::<DmHistoryHello>(bytes);
    bounded::body::<DmHistoryWant>(bytes);
    bounded::body::<DmHistoryPage>(bytes);
    // Page decoding traverses every embedded entry's bounded kind/body.
    bounded::body::<DmHistoryMessage>(bytes);
    bounded::body::<DmHistoryEdit>(bytes);
    bounded::body::<DmHistoryDelete>(bytes);
    bounded::body::<DmHistoryClear>(bytes);
    bounded::body::<DmHistoryRead>(bytes);
    bounded::body::<ChannelReactionPayload>(bytes);
}));
