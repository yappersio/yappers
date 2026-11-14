//! #173: Windows Hello for the chat-lock gate, through the `windows` crate the desktop app
//! already builds with. `UserConsentVerifier` prompts for the device's own authentication and
//! returns nothing but its result; no key is involved and no webview input can assert it.

use windows::Security::Credentials::UI::{
    UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
};
use windows::core::HSTRING;

use crate::presence::Presence;

pub(crate) async fn available() -> bool {
    match UserConsentVerifier::CheckAvailabilityAsync() {
        Ok(operation) => matches!(
            operation.await,
            Ok(UserConsentVerifierAvailability::Available)
        ),
        Err(_) => false,
    }
}

pub(crate) async fn user_presence(reason: &str) -> Presence {
    let operation = match UserConsentVerifier::RequestVerificationAsync(&HSTRING::from(reason)) {
        Ok(operation) => operation,
        Err(_) => return Presence::Unavailable,
    };
    match operation.await {
        Ok(result) if result == UserConsentVerificationResult::Verified => Presence::Verified,
        Ok(result) if result == UserConsentVerificationResult::Canceled => Presence::Cancelled,
        // A device that is absent, busy, or configured out of the prompt cannot authenticate.
        Ok(_) => Presence::Unavailable,
        Err(_) => Presence::Cancelled,
    }
}
