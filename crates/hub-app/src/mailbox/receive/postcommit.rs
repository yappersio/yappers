//! Existing UI/history invalidations run inside the same blocking job after durable commit.
use super::processing::Action;
use hub_core::ids::AccountId;

pub(super) fn ordinary(app: &crate::HubApp, account: AccountId, action: &Action, now_ms: u64) {
    match action {
        Action::Committed {
            peer,
            result,
            history,
            known,
            delete,
            placeholder,
            profile,
            profile_request,
            app_update,
        } => {
            if result.new_delivery && *history {
                super::super::parked::notify(app, account, Some(*peer), None);
                if *delete {
                    app.request_dm_pin_cleanup();
                }
            } else if result.new_delivery && (*known || *placeholder) {
                let _ = app.publish_state_invalidation(
                    account,
                    [
                        crate::StateInvalidationScope::Conversation {
                            peer_account_id: *peer,
                        },
                        crate::StateInvalidationScope::Activity,
                    ],
                );
            }
            if result.new_delivery {
                app.signal_delivery_retry_for_new_work(account, *peer);
                if *profile_request {
                    app.answer_profile_card_request(*peer);
                }
                if let Some(instance) = app_update {
                    app.publish_webxdc_update(account, instance);
                }
            }
            if result.catchup_pending {
                app.notify_dm_history_changed(account);
            }
            if let Some(card) = profile
                && matches!(
                    app.profile_search()
                        .cache_peer_profile_card(account, card, now_ms),
                    Ok(hub_store::ProfileCachePutOutcome::Inserted
                        | hub_store::ProfileCachePutOutcome::Updated)
                )
            {
                app.notify_contact_profiles_changed(account);
            }
        }
        Action::Receipt {
            peer,
            changed: true,
        } => super::super::parked::notify(app, account, Some(*peer), None),
        _ => {}
    }
}
pub(super) fn own(
    app: &crate::HubApp,
    account: AccountId,
    result: &hub_store::mailbox::own_history::OwnHistoryCommit,
) {
    super::super::parked::own_reads(app, account, result);
    if result.changed || result.cancelled.is_some() {
        super::super::parked::notify(app, account, result.peer, result.cancelled);
        if result.changed
            && let Some(instance) = result.app_update
        {
            app.publish_webxdc_update(account, &instance);
        }
    } else if result.catchup_pending {
        app.notify_dm_history_changed(account);
    }
}
