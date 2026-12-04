//! Per-Space consent before an AI model (an MCP client) may read anything through this bot
//! (docs/design/bot-mcp.md 5.8, owner decision 2026-11-29).
//!
//! The members of a Space accepted the bot as a member; they did not necessarily accept that what
//! they write is sent to a model provider. So, before any MCP read in a Space, a Space owner or
//! Admin must press **Allow AI** on a consent card: an ordinary bot message with an embed and
//! buttons, posted by the host (never the script) under the host-reserved custom-id prefix
//! [`PREFIX`]. Any current owner or Admin can withdraw it again with **Stop AI** on the card or
//! the host-reserved command `/ai-off`; `/ai-status` tells anyone the current state.
//!
//! - **Who decides.** A press is a verified `BotInteraction` (signed by the presser's device,
//!   checked by hub-app against the bot's own message and its components). The host accepts it
//!   only on the card it posted for that Space and only when the presser is the Space owner or an
//!   Admin at that moment (`AccountCall::MembersById` `isOwner`/`isAdmin`). The bot's owner gets
//!   no shortcut: when they are an owner/Admin of the Space they press it too.
//! - **What members see.** The card is edited to show the current state, who decided and when
//!   ([`card`]), a pure function of the stored record, so every member reads the same.
//! - **Where it lives.** One sealed document, [`DOCUMENT`], beside the bot's key-value store in
//!   the account folder (local format v1; an unreadable one starts empty, which means no Space
//!   is consented: the safe side).
//! - **A demoted Admin (E33).** Consent is a Space decision: it stands when the Admin who allowed
//!   it is later demoted or leaves, and the card keeps naming them; any current owner/Admin can
//!   stop it.
//! - **A rejoin (E1).** Consent belongs to the bot's membership it was given in: the record keeps
//!   the bot's membership operation, and a kick, ban or leave followed by a rejoin starts a new
//!   membership, so [`Consents::allows`] answers [`AiConsent::NotAllowed`] until a new card is
//!   allowed.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

/// The sealed document holding every Space's consent.
pub const DOCUMENT: &str = "mcp.json";
/// The custom-id prefix the host reserves for itself: a script may neither declare it nor put it
/// on a component it sends.
pub const PREFIX: &str = "yappers.mcp.";
pub const ALLOW: &str = "yappers.mcp.allow";
pub const REFUSE: &str = "yappers.mcp.refuse";
pub const STOP: &str = "yappers.mcp.stop";
/// The host-reserved slash commands: a script may not register them.
pub const AI_OFF: &str = "ai-off";
pub const AI_STATUS: &str = "ai-status";
const VERSION: u32 = 1;
/// Earlier cards kept per Space (scripts may not touch them): the newest this many. An older one
/// is deleted by the host when it falls out, so no consent card is ever left unprotected.
pub const MAX_PAST_CARDS: usize = 16;

/// What the future MCP server checks before any read in a Space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiConsent {
    Allowed,
    NotAllowed,
}

/// Where a Space's consent stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsentState {
    /// The card is posted; nobody decided yet.
    Asked,
    Allowed,
    /// An owner or Admin pressed Refuse before it was ever allowed.
    Refused,
    /// An owner or Admin (or the operator) withdrew it.
    Stopped,
}

/// Who made the last decision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decider {
    /// The member's account id (lowercase hex); empty for the bot's operator.
    pub account: String,
    /// Their display name at that moment (member-authored, shown on the card).
    pub name: String,
    pub at_ms: u64,
}

impl Decider {
    /// The bot's operator (the server's own shell): the kill switch, never an allow.
    #[must_use]
    pub fn operator(at_ms: u64) -> Self {
        Self {
            account: String::new(),
            name: String::new(),
            at_ms,
        }
    }
}

/// One Space's consent record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceConsent {
    pub state: ConsentState,
    pub channel: String,
    /// The card's message (its create operation id): the only message whose buttons count.
    pub card: String,
    /// The bot's membership operation when the card was posted (E1).
    pub membership: String,
    pub asked_at_ms: u64,
    /// Who allowed it last, kept after a stop so the card can say so.
    #[serde(default)]
    pub allowed: Option<Decider>,
    /// Who made the last decision (allow, refuse or stop).
    #[serde(default)]
    pub decided: Option<Decider>,
    /// The Space's earlier cards (replaced by a new ask): their buttons no longer count, and a
    /// script may not edit, delete or react to them either. At most [`MAX_PAST_CARDS`].
    #[serde(default)]
    pub past_cards: Vec<PastCard>,
    /// Earlier cards past [`MAX_PAST_CARDS`] whose delete has not succeeded yet: still off limits
    /// to scripts, deleted again on the next consent event or `/ai-status`, and dropped only once
    /// the delete succeeds or the card is seen deleted.
    #[serde(default)]
    pub pending_delete: Vec<PastCard>,
}

/// An earlier consent card: where it is, so the host can delete it once it falls out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PastCard {
    pub channel: String,
    pub card: String,
}

/// A button on the card, by its custom id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Allow,
    Refuse,
    Stop,
}

impl Press {
    #[must_use]
    pub fn of(custom_id: &str) -> Option<Self> {
        match custom_id {
            ALLOW => Some(Self::Allow),
            REFUSE => Some(Self::Refuse),
            STOP => Some(Self::Stop),
            _ => None,
        }
    }
}

/// Why a press or command changed nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// No card was posted in this Space.
    NoCard,
    /// The press is on another message than the Space's current card.
    NotTheCard,
    /// The presser is neither the Space owner nor an Admin.
    NotAnAdmin,
    /// The card was posted in an earlier membership of the bot (it was kicked, banned or left
    /// and joined again): only a new card counts (E1).
    StaleMembership,
}

/// The next state after `press` by a member, or why it is refused. A pure function: every check
/// a press needs that does not read the account.
pub fn decide(
    current: Option<&SpaceConsent>,
    membership: Option<&str>,
    message: &str,
    press: Press,
    owner_or_admin: bool,
) -> Result<ConsentState, Refused> {
    let current = current.ok_or(Refused::NoCard)?;
    if current.card != message {
        return Err(Refused::NotTheCard);
    }
    if membership != Some(current.membership.as_str()) {
        return Err(Refused::StaleMembership);
    }
    if !owner_or_admin {
        return Err(Refused::NotAnAdmin);
    }
    Ok(match (press, current.state) {
        (Press::Allow, _) => ConsentState::Allowed,
        (Press::Refuse | Press::Stop, ConsentState::Allowed | ConsentState::Stopped) => {
            ConsentState::Stopped
        }
        (Press::Refuse | Press::Stop, ConsentState::Asked | ConsentState::Refused) => {
            ConsentState::Refused
        }
    })
}

/// Every Space's consent, sealed in the account folder.
pub struct Consents {
    dir: PathBuf,
    state: Mutex<Document>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Document {
    v: u32,
    /// Whether the host shows the AI badge (and publishes `/ai-off` and `/ai-status`).
    #[serde(default)]
    badge: bool,
    #[serde(default)]
    spaces: BTreeMap<String, SpaceConsent>,
}

impl Consents {
    /// Opens the record sealed in `dir`; an unreadable one, or one of another version, starts
    /// empty (no Space consented).
    #[must_use]
    pub fn open(dir: &Path) -> Self {
        let state = hub_store::data_key::read_document(dir, DOCUMENT)
            .and_then(|bytes| serde_json::from_slice::<Document>(&bytes).ok())
            .filter(|document| document.v == VERSION)
            .unwrap_or(Document {
                v: VERSION,
                ..Document::default()
            });
        Self {
            dir: dir.to_path_buf(),
            state: Mutex::new(state),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, Document> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn get(&self, space: &str) -> Option<SpaceConsent> {
        self.state().spaces.get(space).cloned()
    }

    #[must_use]
    pub fn all(&self) -> BTreeMap<String, SpaceConsent> {
        self.state().spaces.clone()
    }

    /// Whether `message` is one of the host's consent cards, current or earlier, in any Space.
    #[must_use]
    pub fn is_card(&self, message: &str) -> bool {
        self.state().spaces.values().any(|record| {
            record.card.eq_ignore_ascii_case(message)
                || record
                    .past_cards
                    .iter()
                    .chain(&record.pending_delete)
                    .any(|past| past.card.eq_ignore_ascii_case(message))
        })
    }

    /// Whether the host shows the AI badge.
    #[must_use]
    pub fn badge(&self) -> bool {
        self.state().badge
    }

    /// Applies `change` and seals the document at once (changes are rare); a failed seal keeps
    /// the document as it was.
    fn change(&self, change: impl FnOnce(&mut Document)) -> std::io::Result<()> {
        let mut state = self.state();
        let mut next = state.clone();
        change(&mut next);
        let bytes = serde_json::to_vec(&next).map_err(std::io::Error::other)?;
        hub_store::data_key::write_document(&self.dir, DOCUMENT, &bytes)?;
        *state = next;
        Ok(())
    }

    /// Replaces `space`'s record.
    pub fn put(&self, space: &str, record: SpaceConsent) -> std::io::Result<()> {
        self.change(|document| {
            document.spaces.insert(space.to_owned(), record);
        })
    }

    /// Records whether the host shows the AI badge.
    pub fn set_badge(&self, on: bool) -> std::io::Result<()> {
        self.change(|document| document.badge = on)
    }

    /// Whether `space` is consented for the bot's membership `membership` (its current one).
    #[must_use]
    pub fn allows(&self, space: &str, membership: Option<&str>) -> AiConsent {
        let state = self.state();
        match (state.spaces.get(space), membership) {
            (Some(record), Some(membership))
                if record.state == ConsentState::Allowed && record.membership == membership =>
            {
                AiConsent::Allowed
            }
            _ => AiConsent::NotAllowed,
        }
    }
}

/// `ms` since the Unix epoch as `YYYY-MM-DD HH:MM UTC`.
#[must_use]
pub fn utc(ms: u64) -> String {
    let secs = ms / 1000;
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rest = secs % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        rest / 3600,
        (rest % 3600) / 60
    )
}

/// How a decider is named on the card: their name and the start of their account id, so a
/// member can tell two people of one name apart; the operator as such.
fn who(decider: &Decider) -> String {
    if decider.account.is_empty() {
        return "the bot's operator".to_owned();
    }
    let short: String = decider.account.chars().take(8).collect();
    let name = crate::text::clean(&decider.name, 64);
    if name.is_empty() {
        short
    } else {
        format!("{name} ({short})")
    }
}

const ASK: &str = "This bot can be operated by an AI model through MCP. Messages in the channels \
its owner grants (public channels and the last 7 days by default) may then be sent to the \
company that runs the model. A Space owner or Admin must allow this; any of them can stop it at \
any time with Stop AI or /ai-off.";

/// The card's text, embed and buttons for `record`: the same for every member and every device.
#[must_use]
pub fn card(record: &SpaceConsent) -> Value {
    let (status, color, buttons) = match record.state {
        ConsentState::Asked => (
            "Not allowed yet.".to_owned(),
            0x00f5_a524,
            json!([
                {"label": "Allow AI", "custom_id": ALLOW, "style": "success"},
                {"label": "Refuse", "custom_id": REFUSE, "style": "danger"},
            ]),
        ),
        ConsentState::Allowed => {
            let since = record.allowed.as_ref().or(record.decided.as_ref());
            (
                since.map_or_else(
                    || "AI operated.".to_owned(),
                    |d| format!("AI operated since {}, allowed by {}.", utc(d.at_ms), who(d)),
                ),
                0x002f_9e44,
                json!([{"label": "Stop AI", "custom_id": STOP, "style": "danger"}]),
            )
        }
        ConsentState::Refused | ConsentState::Stopped => {
            let verb = if record.state == ConsentState::Refused {
                "Refused"
            } else {
                "Stopped"
            };
            (
                record.decided.as_ref().map_or_else(
                    || format!("{verb}."),
                    |d| format!("{verb} by {} on {}.", who(d), utc(d.at_ms)),
                ),
                0x00e0_3131,
                json!([{"label": "Allow AI", "custom_id": ALLOW, "style": "success"}]),
            )
        }
    };
    json!({
        // A channel message needs text or an attachment; the text is also what a reader
        // without embeds shows.
        "text": format!("AI access to this Space: {status}"),
        "embeds": [{
            "title": "AI access to this Space",
            "description": ASK,
            "color": color,
            "fields": [{"name": "Status", "value": status}],
        }],
        "components": [{"buttons": buttons}],
    })
}

/// The `/ai-status` answer.
#[must_use]
pub fn status_text(record: Option<&SpaceConsent>, consent: AiConsent) -> String {
    match (record, consent) {
        (Some(record), AiConsent::Allowed) => {
            let since = record.allowed.as_ref().or(record.decided.as_ref());
            since.map_or_else(
                || "AI access: allowed.".to_owned(),
                |d| {
                    format!(
                        "AI access: allowed since {} by {}. Any Space owner or Admin can stop it with /ai-off.",
                        utc(d.at_ms),
                        who(d)
                    )
                },
            )
        }
        _ => "AI access: not allowed. No AI model reads this Space through this bot.".to_owned(),
    }
}

/// The commands the host publishes for an AI-operated bot, first in its list.
#[must_use]
pub fn host_commands() -> Vec<crate::protocol::SlashCommand> {
    [
        (
            AI_OFF,
            "Stop AI access to this Space (a Space owner or Admin)",
        ),
        (
            AI_STATUS,
            "Whether an AI model may read this Space through this bot",
        ),
    ]
    .into_iter()
    .map(|(name, description)| crate::protocol::SlashCommand {
        name: name.to_owned(),
        description: description.to_owned(),
        options: Vec::new(),
        admin: false,
        destructive: false,
    })
    .collect()
}

/// Whether a script's components JSON names the host's reserved prefix anywhere.
#[must_use]
pub fn names_reserved(components: &Value) -> bool {
    match components {
        Value::String(text) => text.starts_with(PREFIX),
        Value::Array(items) => items.iter().any(names_reserved),
        Value::Object(map) => map.values().any(names_reserved),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked() -> SpaceConsent {
        SpaceConsent {
            state: ConsentState::Asked,
            channel: "c".repeat(64),
            card: "m".repeat(64),
            membership: "j".repeat(64),
            asked_at_ms: 1,
            allowed: None,
            decided: None,
            past_cards: Vec::new(),
            pending_delete: Vec::new(),
        }
    }

    /// `decide` for the record's own membership.
    fn decide(
        current: Option<&SpaceConsent>,
        message: &str,
        press: Press,
        owner_or_admin: bool,
    ) -> Result<ConsentState, Refused> {
        super::decide(
            current,
            Some(&"j".repeat(64)),
            message,
            press,
            owner_or_admin,
        )
    }

    #[test]
    fn a_press_on_a_card_of_an_earlier_membership_is_refused() {
        let record = asked();
        let card = record.card.clone();
        assert_eq!(
            super::decide(Some(&record), Some("k"), &card, Press::Allow, true),
            Err(Refused::StaleMembership)
        );
        assert_eq!(
            super::decide(Some(&record), None, &card, Press::Allow, true),
            Err(Refused::StaleMembership)
        );
    }

    #[test]
    fn only_an_owner_or_admin_on_the_card_decides() {
        let record = asked();
        let card = record.card.clone();
        assert_eq!(
            decide(Some(&record), &card, Press::Allow, true),
            Ok(ConsentState::Allowed)
        );
        assert_eq!(
            decide(Some(&record), &card, Press::Allow, false),
            Err(Refused::NotAnAdmin)
        );
        assert_eq!(
            decide(Some(&record), &"x".repeat(64), Press::Allow, true),
            Err(Refused::NotTheCard)
        );
        assert_eq!(
            decide(None, &card, Press::Allow, true),
            Err(Refused::NoCard)
        );
        assert_eq!(
            decide(Some(&record), &card, Press::Refuse, true),
            Ok(ConsentState::Refused)
        );
        let allowed = SpaceConsent {
            state: ConsentState::Allowed,
            ..asked()
        };
        assert_eq!(
            decide(Some(&allowed), &card, Press::Stop, true),
            Ok(ConsentState::Stopped)
        );
        // A late Refuse on an allowed card stops it too.
        assert_eq!(
            decide(Some(&allowed), &card, Press::Refuse, true),
            Ok(ConsentState::Stopped)
        );
        assert_eq!(Press::of("yappers.mcp.other"), None);
    }

    #[test]
    fn consent_is_sealed_and_bound_to_the_membership() {
        let dir = tempfile::tempdir().unwrap();
        let consents = Consents::open(dir.path());
        let space = "s".repeat(64);
        assert_eq!(consents.allows(&space, Some("j")), AiConsent::NotAllowed);
        consents
            .put(
                &space,
                SpaceConsent {
                    state: ConsentState::Allowed,
                    membership: "j".into(),
                    ..asked()
                },
            )
            .unwrap();
        let raw = std::fs::read(dir.path().join(DOCUMENT)).unwrap();
        assert!(
            !raw.windows(7).any(|w| w == b"allowed"),
            "the file is sealed"
        );
        let reopened = Consents::open(dir.path());
        assert_eq!(reopened.allows(&space, Some("j")), AiConsent::Allowed);
        // A rejoin is a new membership; no membership (not a member) is never consented.
        assert_eq!(reopened.allows(&space, Some("k")), AiConsent::NotAllowed);
        assert_eq!(reopened.allows(&space, None), AiConsent::NotAllowed);
        assert!(reopened.is_card(&"M".repeat(64)));
        assert!(!reopened.is_card(&"x".repeat(64)));
        assert!(!reopened.badge());
        reopened.set_badge(true).unwrap();
        assert!(Consents::open(dir.path()).badge());
    }

    #[test]
    fn the_card_follows_the_record() {
        let ada = Decider {
            account: "ab".repeat(32),
            name: "Ada".into(),
            at_ms: 1_790_000_000_000,
        };
        let asked = card(&asked());
        assert_eq!(asked["components"][0]["buttons"][0]["custom_id"], ALLOW);
        assert_eq!(asked["components"][0]["buttons"][1]["custom_id"], REFUSE);
        let allowed = card(&SpaceConsent {
            state: ConsentState::Allowed,
            allowed: Some(ada.clone()),
            decided: Some(ada.clone()),
            ..self::asked()
        });
        assert_eq!(allowed["components"][0]["buttons"][0]["custom_id"], STOP);
        assert_eq!(
            allowed["embeds"][0]["fields"][0]["value"],
            "AI operated since 2026-09-21 14:13 UTC, allowed by Ada (abababab)."
        );
        let stopped = card(&SpaceConsent {
            state: ConsentState::Stopped,
            allowed: Some(ada),
            decided: Some(Decider::operator(1_790_000_000_000)),
            ..self::asked()
        });
        assert_eq!(
            stopped["embeds"][0]["fields"][0]["value"],
            "Stopped by the bot's operator on 2026-09-21 14:13 UTC."
        );
        // Every card parses as a bot message.
        for value in [&asked, &allowed, &stopped] {
            crate::protocol::parse_embeds(value, "embeds", 0).unwrap();
            crate::protocol::parse_components(value, "components").unwrap();
        }
    }

    #[test]
    fn reserved_ids_are_found_anywhere_in_components() {
        assert!(names_reserved(
            &json!([{"buttons": [{"label": "x", "custom_id": "yappers.mcp.allow"}]}])
        ));
        assert!(names_reserved(
            &json!([{"select": {"custom_id": "yappers.mcp.x", "options": []}}])
        ));
        assert!(!names_reserved(
            &json!([{"buttons": [{"label": "yappers", "custom_id": "vote:yes"}]}])
        ));
    }
}
