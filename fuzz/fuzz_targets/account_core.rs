#![no_main]
mod bounded;
use hub_core::{
    domain::{AccountCheckpoint, AccountOperationPayload, DeviceFeatures, ProfileSet},
    governance::DocumentIdBody,
};
libfuzzer_sys::fuzz_target!(|data: &[u8]| bounded::input(data, |bytes| {
    bounded::body::<AccountOperationPayload>(bytes);
    bounded::body::<DeviceFeatures>(bytes);
    bounded::body::<AccountCheckpoint>(bytes);
    bounded::body::<ProfileSet>(bytes);
    bounded::body::<DocumentIdBody>(bytes);
}));
