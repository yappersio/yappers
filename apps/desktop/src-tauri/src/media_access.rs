//! The system's microphone and camera grant, asked by the app itself before a
//! call's permission probe (`features/calls/callPermissions.ts`).
//!
//! macOS (Mac QA 2026-12-04): when the webview's own `getUserMedia` was the
//! first to ask, the person allowed the microphone in the system prompt and
//! the call still waited on "Allow microphone" until Yappers restarted. The
//! app now asks AVFoundation first: once the system answered, the webview's
//! probe finds the grant already decided and opens the device at once. A
//! refusal (or a Mac policy that restricts the device) is answered as
//! `denied` without asking the webview at all.
//!
//! Every other platform answers `unknown`: the webview's probe asks there as
//! before.

use serde::{Deserialize, Serialize};

/// The device whose grant is asked.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MediaAccessKind {
    Microphone,
    Camera,
}

/// The system's answer. Only macOS asks, so only it answers granted or denied.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MediaAccess {
    Granted,
    Denied,
    /// This platform has no grant the app asks for itself: the webview's
    /// probe asks.
    Unknown,
}

#[tauri::command]
pub async fn media_access_request(kind: MediaAccessKind) -> MediaAccess {
    platform::request(kind).await
}

#[cfg(target_os = "macos")]
mod platform {
    use std::sync::Mutex;

    use block2::RcBlock;
    use hub_core::sync::LockExt;
    use objc2::{
        msg_send,
        runtime::{AnyClass, Bool},
    };
    use objc2_foundation::NSString;
    use tokio::sync::oneshot;

    use super::{MediaAccess, MediaAccessKind};

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {
        static AVMediaTypeAudio: &'static NSString;
        static AVMediaTypeVideo: &'static NSString;
    }

    /// `AVAuthorizationStatus`.
    const NOT_DETERMINED: isize = 0;
    const AUTHORIZED: isize = 3;

    pub(super) async fn request(kind: MediaAccessKind) -> MediaAccess {
        // Nothing Objective-C lives across the await: the future stays `Send`.
        let answer = match ask(kind) {
            Ok(answer) => answer,
            Err(decided) => return decided,
        };
        match answer.await {
            Ok(true) => MediaAccess::Granted,
            Ok(false) => MediaAccess::Denied,
            Err(_) => MediaAccess::Unknown,
        }
    }

    /// The grant already decided, or the system's prompt opened with the
    /// channel its answer comes back on.
    fn ask(kind: MediaAccessKind) -> Result<oneshot::Receiver<bool>, MediaAccess> {
        let Some(device) = AnyClass::get(c"AVCaptureDevice") else {
            return Err(MediaAccess::Unknown);
        };
        // SAFETY: AVFoundation's constant media types, alive for the process.
        let media_type: &'static NSString = unsafe {
            match kind {
                MediaAccessKind::Microphone => AVMediaTypeAudio,
                MediaAccessKind::Camera => AVMediaTypeVideo,
            }
        };
        // SAFETY: `+[AVCaptureDevice authorizationStatusForMediaType:]` takes
        // a media type and answers an `AVAuthorizationStatus` (NSInteger).
        let status: isize =
            unsafe { msg_send![device, authorizationStatusForMediaType: media_type] };
        match status {
            AUTHORIZED => return Err(MediaAccess::Granted),
            NOT_DETERMINED => {}
            // Denied or restricted: only System Settings can change it.
            _ => return Err(MediaAccess::Denied),
        }
        let (reply, answer) = oneshot::channel::<bool>();
        let reply = Mutex::new(Some(reply));
        let handler = RcBlock::new(move |granted: Bool| {
            if let Some(reply) = reply.lock_unpoisoned().take() {
                let _ = reply.send(granted.as_bool());
            }
        });
        // SAFETY: `+[AVCaptureDevice requestAccessForMediaType:completionHandler:]`
        // takes a media type and a `void (^)(BOOL)` block, which it copies and
        // calls once, on any thread; the block only touches its mutex.
        let () = unsafe {
            msg_send![device, requestAccessForMediaType: media_type, completionHandler: &*handler]
        };
        Ok(answer)
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::{MediaAccess, MediaAccessKind};

    pub(super) async fn request(_kind: MediaAccessKind) -> MediaAccess {
        MediaAccess::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_and_answer_have_the_frontends_names() {
        assert_eq!(
            serde_json::from_str::<MediaAccessKind>("\"microphone\"").unwrap(),
            MediaAccessKind::Microphone
        );
        assert_eq!(
            serde_json::from_str::<MediaAccessKind>("\"camera\"").unwrap(),
            MediaAccessKind::Camera
        );
        assert!(serde_json::from_str::<MediaAccessKind>("\"screen\"").is_err());
        assert_eq!(
            serde_json::to_string(&MediaAccess::Granted).unwrap(),
            "\"granted\""
        );
        assert_eq!(
            serde_json::to_string(&MediaAccess::Denied).unwrap(),
            "\"denied\""
        );
        assert_eq!(
            serde_json::to_string(&MediaAccess::Unknown).unwrap(),
            "\"unknown\""
        );
    }

    #[cfg(not(target_os = "macos"))]
    #[tokio::test]
    async fn other_platforms_leave_the_asking_to_the_webview() {
        assert_eq!(
            media_access_request(MediaAccessKind::Microphone).await,
            MediaAccess::Unknown
        );
    }
}
