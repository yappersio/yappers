#![no_main]
mod bounded;
use hub_core::dm_history_share::{
    DmHistoryShareClose, DmHistoryShareDecision, DmHistoryShareFrame, DmHistoryShareGrantPacket,
    DmHistoryShareGrantUnsigned, DmHistoryShareHello, DmHistorySharePage, DmHistoryShareRequest,
    DmHistoryShareWant, SignedDmHistoryShareGrant,
};
libfuzzer_sys::fuzz_target!(|data: &[u8]| bounded::input(data, |bytes| {
    bounded::body::<DmHistoryShareRequest>(bytes);
    bounded::body::<DmHistoryShareGrantUnsigned>(bytes);
    bounded::body::<SignedDmHistoryShareGrant>(bytes);
    bounded::body::<DmHistoryShareGrantPacket>(bytes);
    bounded::body::<DmHistoryShareFrame>(bytes);
    bounded::body::<DmHistoryShareHello>(bytes);
    bounded::body::<DmHistoryShareWant>(bytes);
    bounded::body::<DmHistorySharePage>(bytes);
    bounded::body::<DmHistoryShareClose>(bytes);
    bounded::body::<DmHistoryShareDecision>(bytes);
}));
