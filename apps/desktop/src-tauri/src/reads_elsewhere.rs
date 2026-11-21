//! A conversation read on a sibling device dismisses this device's notices of it, for as long as
//! the account runs (owner decision 2026-11-21). Every host follows the same event: the desktop
//! removes the conversation's system notifications (`system_notification`), Android its notices in
//! the notification centre (`AndroidNotificationEngine.kt`), iOS the delivered notices whose
//! thread names it (`IOSPush.swift`).

use hub_app::ReadElsewhere;
use hub_core::ids::AccountId;
use tauri::AppHandle;

pub(crate) fn spawn(app: AppHandle, runtime: &std::sync::Arc<crate::account_host::AccountRuntime>) {
    let mut reads = runtime.state().subscribe_reads_elsewhere();
    runtime.spawn("reads-elsewhere", async move {
        loop {
            match reads.recv().await {
                Ok((account, read)) => dismiss(&app, account, read),
                // A skipped dismissal leaves a notice up; nothing else depends on it.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
        }
    });
}

#[cfg(desktop)]
fn dismiss(app: &AppHandle, account: AccountId, read: ReadElsewhere) {
    crate::system_notification::dismiss_read_elsewhere(app, account, read);
}

#[cfg(target_os = "android")]
fn dismiss(_app: &AppHandle, account: AccountId, read: ReadElsewhere) {
    let read = mobile_conversation(account, read);
    crate::android_background::dismiss_conversation(&read.account_id, &read.tag);
}

#[cfg(target_os = "ios")]
fn dismiss(_app: &AppHandle, account: AccountId, read: ReadElsewhere) {
    // An account switch clears every notice, so the delivered ones are the open account's.
    crate::ios_push::dismiss_conversation(&mobile_conversation(account, read).tag);
}

/// The conversation a sibling read names, as the mobile notification centres key it: the
/// account and the tag Android's engine posts its notices under (`conversationTag`), which iOS
/// matches its notices' threads against.
#[cfg(any(mobile, test))]
#[derive(Debug, PartialEq, Eq)]
struct MobileConversation {
    account_id: String,
    tag: String,
}

#[cfg(any(mobile, test))]
fn mobile_conversation(account: AccountId, read: ReadElsewhere) -> MobileConversation {
    use crate::state::encode_id;
    let tag = match read {
        ReadElsewhere::Direct { peer_account_id } => {
            format!("direct:{}", encode_id(peer_account_id.as_bytes()))
        }
        ReadElsewhere::Channel {
            room_id,
            channel_id,
        } => format!(
            "channel:{}/{}",
            encode_id(room_id.as_bytes()),
            encode_id(channel_id.as_bytes())
        ),
    };
    MobileConversation {
        account_id: encode_id(account.as_bytes()),
        tag,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::encode_id;

    #[test]
    fn a_sibling_read_names_the_tag_the_mobile_centres_post_under() {
        let account = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        let room = hub_core::ids::RoomId::from_bytes([3; 32]);
        let channel = hub_core::ids::RoomChannelId::from_bytes([4; 32]);
        assert_eq!(
            mobile_conversation(
                account,
                ReadElsewhere::Direct {
                    peer_account_id: peer
                }
            ),
            MobileConversation {
                account_id: encode_id(account.as_bytes()),
                tag: format!("direct:{}", encode_id(peer.as_bytes())),
            }
        );
        assert_eq!(
            mobile_conversation(
                account,
                ReadElsewhere::Channel {
                    room_id: room,
                    channel_id: channel
                }
            ),
            MobileConversation {
                account_id: encode_id(account.as_bytes()),
                tag: format!(
                    "channel:{}/{}",
                    encode_id(room.as_bytes()),
                    encode_id(channel.as_bytes())
                ),
            }
        );
    }
}
