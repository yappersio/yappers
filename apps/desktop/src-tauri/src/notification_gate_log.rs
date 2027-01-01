//! The webview's notification gate decisions, logged on every platform (test 0.0.1 #57, mobile
//! m1): phones need them as much as desktops to tell why a notice made no sound or did not show.

/// What the webview's notification gate decided about one piece of news (test 0.0.1 #57), for
/// the log only: the kind of news, `shown` or `suppressed`, and why. Only the known words are
/// logged, so nothing the page sends can put content or ids in the log.
#[tauri::command]
pub fn log_notification_gate(kind: String, outcome: String, reason: String) {
    const KINDS: &[&str] = &[
        "directMessage",
        "channelMessage",
        "mention",
        "roleMention",
        "reply",
        "friendRequest",
        "friendAccepted",
        "spaceInvite",
        "call",
        "other",
    ];
    const OUTCOMES: &[&str] = &["shown", "suppressed"];
    const REASONS: &[&str] = &[
        "none",
        "do_not_disturb",
        "notifications_off",
        "no_toast",
        "viewing",
        "rate_limited",
        "space_muted",
        "channel_muted",
        "chat_muted",
        "kind_disabled",
        "quiet",
        "duplicate",
        "level_mentions",
        "level_nothing",
        "late_history",
        "permission_denied",
        "not_current",
        "decision_null",
        "group_silent",
        "chat_locked",
        "already_read",
        "sound_stuck",
    ];
    let known = |list: &[&'static str], value: &str| {
        list.iter()
            .copied()
            .find(|known| *known == value)
            .unwrap_or("unknown")
    };
    tracing::info!(
        kind = known(KINDS, &kind),
        outcome = known(OUTCOMES, &outcome),
        reason = known(REASONS, &reason),
        "notification gate"
    );
}
