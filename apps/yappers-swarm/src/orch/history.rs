//! Exact signed history floors reported by each device's governance reader.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

impl super::exec::Exec {
    pub async fn refresh_history(
        &self,
        space: &str,
        account: &str,
        device: &str,
    ) -> Result<(), String> {
        let room = self.space_id(space).ok_or("Space ID missing")?;
        let slot = self.fleet.slot(device).ok_or("device missing")?;
        let answer = self
            .fleet
            .call(
                &slot,
                "space_history",
                serde_json::json!({"spaceId":room}),
                self.command_timeout(),
            )
            .await;
        self.log.write(
            &serde_json::json!({"event":"history_evidence", "space":space,
            "account":account,"device":device,"evidence":answer.as_ref().ok().map(|v| &v.result),
            "error":answer.as_ref().err().map(|e| e.code())}),
        );
        let answer = answer.map_err(|e| e.code())?;
        let mut ledger = super::ledger::lock(&self.ledger);
        if let Some(member) = ledger
            .spaces
            .get_mut(space)
            .and_then(|s| s.members.get_mut(account))
        {
            record(member, &answer.result)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ChannelHistory {
    NoAccess,
    AllRetained,
    FromAnchor {
        created_at_ms: u64,
        operation_id: String,
    },
}

impl ChannelHistory {
    /// Whether an item signed at `created_at_ms` must show (`Some(true)`), must not show
    /// (`Some(false)`), or may show either way (`None`). The product's history floor is the
    /// anchor less the allowed clock skew (`ScopedHistoryAnchor::floor_ms`): an item signed in
    /// that window before the anchor may show to the joiner, one signed before it never does.
    #[must_use]
    pub fn judges(&self, created_at_ms: u64) -> Option<bool> {
        match self {
            Self::FromAnchor {
                created_at_ms: anchor,
                ..
            } if created_at_ms < *anchor => {
                let floor = anchor.saturating_sub(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
                if created_at_ms >= floor {
                    None
                } else {
                    Some(false)
                }
            }
            _ => Some(self.shows(created_at_ms)),
        }
    }

    /// Whether an item signed at `created_at_ms` is sure to show: from the anchor on.
    #[must_use]
    pub fn shows(&self, created_at_ms: u64) -> bool {
        match self {
            Self::NoAccess => false,
            Self::AllRetained => true,
            Self::FromAnchor {
                created_at_ms: floor,
                ..
            } => created_at_ms >= *floor,
        }
    }
}

pub fn channels(evidence: &Value) -> Result<BTreeMap<String, ChannelHistory>, String> {
    let channels: BTreeMap<String, ChannelHistory> =
        serde_json::from_value(evidence["channels"].clone()).map_err(|e| e.to_string())?;
    // Governance fails closed with MAX until an anchor's signed record is held.
    if channels.values().any(|history| {
        matches!(
            history,
            ChannelHistory::FromAnchor {
                created_at_ms: u64::MAX,
                ..
            }
        )
    }) {
        return Err("the signed anchor record is not available".into());
    }
    Ok(channels)
}

pub fn record(member: &mut super::ledger::MemberRecord, evidence: &Value) -> Result<(), String> {
    let history = channels(evidence)?;
    let membership = evidence["membershipOperationId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("missing membership")?;
    member.membership_operation_id = Some(membership.to_owned());
    member.history = history;
    // Only an explicitly queued redemption can finish asynchronously.
    // The device's governance reader requires a current local membership.
    if member.queued && member.joined_at.is_none() {
        member.joined_at = Some(crate::now_ms());
        member.error = None;
        member.queued = false;
    }
    Ok(())
}

#[test]
fn queued_join_requires_membership_evidence_and_cannot_admit_a_stranger() {
    use super::ledger::MemberRecord;
    let mut member = MemberRecord {
        queued: true,
        ..MemberRecord::default()
    };
    assert!(record(&mut member, &serde_json::json!({"channels":{}})).is_err());
    assert_eq!(member.joined_at, None);
    let signed = serde_json::json!({"membershipOperationId":"52c58143","channels":{}});
    record(&mut member, &signed).unwrap();
    assert!(member.joined_at.is_some());
    let mut stranger = MemberRecord::default();
    record(&mut stranger, &signed).unwrap();
    assert_eq!(stranger.joined_at, None);
}

/// Refreshes auxiliary fetch/moderation expectations; each final read is still judged
/// against its own device's evidence, including malformed or missing evidence.
pub fn record_dump(ledger: &mut super::ledger::Ledger, device: &str, dump: &Value) {
    let Some(account) = ledger.devices.get(device).map(|d| d.account.clone()) else {
        return;
    };
    for detail in dump["spaceDetails"].as_array().into_iter().flatten() {
        if let Some(space) = ledger
            .spaces
            .values_mut()
            .find(|space| space.space_id.as_deref() == detail["spaceId"].as_str())
            && let Some(member) = space.members.get_mut(&account)
        {
            let _ = record(member, &detail["history"]);
        }
        for channel in detail["channels"].as_array().into_iter().flatten() {
            for message in channel["messages"].as_array().into_iter().flatten() {
                if let Some(marker) = message["content"]["text"]
                    .as_str()
                    .and_then(crate::nonce::item_of)
                    && let Some(item) = ledger.items.get_mut(&marker)
                {
                    item.created_at_ms = message["createdAtMs"].as_u64();
                }
            }
        }
    }
}

/// [`ChannelHistory::judges`] for `account` in `space`: whether an item signed at
/// `created_at_ms` must show (`Some(true)`), must not show (`Some(false)`), or may show either
/// way inside the floor's allowed clock skew (`None`). The owner reads everything; a member
/// without the channel's signed history reads nothing.
#[must_use]
pub fn judges(
    space: &super::ledger::SpaceRecord,
    account: &str,
    channel: &str,
    created_at_ms: u64,
) -> Option<bool> {
    if space.owner == account {
        return Some(true);
    }
    space
        .members
        .get(account)
        .and_then(|member| member.history.get(channel))
        .map_or(Some(false), |history| history.judges(created_at_ms))
}

#[must_use]
pub fn entitles(
    space: &super::ledger::SpaceRecord,
    account: &str,
    channel: &str,
    created_at_ms: u64,
) -> bool {
    space.owner == account
        || space
            .members
            .get(account)
            .and_then(|member| member.history.get(channel))
            .is_some_and(|history| history.shows(created_at_ms))
}
