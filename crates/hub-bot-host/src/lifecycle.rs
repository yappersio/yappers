//! The lifecycle events a bot's script gets beside the account's own events: `ready` once per
//! run, `space_joined`, `space_synced` and `space_left`. (`stop` comes from the supervisor,
//! `tick` from [`crate::schedule`].)
//!
//! The host compares the account's Space list (Spaces and groups, with the ones this device
//! is still fetching) with the last one it saw: a Space new to the list is joined, one whose
//! state this device now holds is synced, one gone from the list (or no longer a member there)
//! is left. The list read at a script's `hello` is its baseline, so a restart repeats nothing.
//! The cost is one list read per check, never per member or message.
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// One Space (or group) in the account's list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceSeen {
    pub name: Value,
    pub group: bool,
    /// This device holds the Space's state (false while it is still being fetched).
    pub held: bool,
}

/// A change between two looks at the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpaceChange {
    Joined { space: String, seen: SpaceSeen },
    Synced { space: String, seen: SpaceSeen },
    Left { space: String, seen: SpaceSeen },
}

/// The Spaces of an account `Spaces` answer: held member rows, then the ones still fetching.
/// `skip` names rooms the host holds back (an "Add a bot" join not verified yet).
pub fn read_spaces(answer: &Value, skip: impl Fn(&str) -> bool) -> BTreeMap<String, SpaceSeen> {
    let mut spaces = BTreeMap::new();
    for row in answer["spaces"].as_array().into_iter().flatten() {
        let Some(id) = row["spaceId"].as_str() else {
            continue;
        };
        if row["isMember"] == false || skip(id) {
            continue;
        }
        spaces.insert(
            id.to_owned(),
            SpaceSeen {
                name: row["name"].clone(),
                group: row["isGroup"] == true,
                held: true,
            },
        );
    }
    for row in answer["syncing"].as_array().into_iter().flatten() {
        let Some(id) = row["spaceId"].as_str() else {
            continue;
        };
        if skip(id) || spaces.contains_key(id) {
            continue;
        }
        spaces.insert(
            id.to_owned(),
            SpaceSeen {
                name: row["name"].clone(),
                group: false,
                held: false,
            },
        );
    }
    spaces
}

/// The Spaces last seen.
#[derive(Debug, Default)]
pub struct SpaceTracker {
    spaces: BTreeMap<String, SpaceSeen>,
    /// A baseline was read; until then the next look only becomes one.
    known: bool,
}

impl SpaceTracker {
    /// Takes `now` as the baseline, with no changes (a script's `hello`); `None` when the list
    /// could not be read, so the next look is the baseline instead of a burst of joins.
    pub fn reset(&mut self, now: Option<BTreeMap<String, SpaceSeen>>) {
        self.known = now.is_some();
        self.spaces = now.unwrap_or_default();
    }

    /// The Spaces last seen.
    pub fn contains(&self, space: &str) -> bool {
        self.spaces.contains_key(space)
    }

    /// The changes from the last look to `now`, which becomes the last look.
    pub fn diff(&mut self, now: BTreeMap<String, SpaceSeen>) -> Vec<SpaceChange> {
        if !std::mem::replace(&mut self.known, true) {
            self.spaces = now;
            return Vec::new();
        }
        let mut changes = Vec::new();
        for (space, before) in &self.spaces {
            if !now.contains_key(space) {
                changes.push(SpaceChange::Left {
                    space: space.clone(),
                    seen: before.clone(),
                });
            }
        }
        for (space, seen) in &now {
            match self.spaces.get(space) {
                None => {
                    changes.push(SpaceChange::Joined {
                        space: space.clone(),
                        seen: seen.clone(),
                    });
                    if seen.held {
                        changes.push(SpaceChange::Synced {
                            space: space.clone(),
                            seen: seen.clone(),
                        });
                    }
                }
                Some(before) if !before.held && seen.held => changes.push(SpaceChange::Synced {
                    space: space.clone(),
                    seen: seen.clone(),
                }),
                Some(_) => {}
            }
        }
        self.spaces = now;
        changes
    }

    /// The `ready` event's lists: `{spaces, syncing}`, each `[{id, name, group?}]`.
    pub fn summary(&self) -> (Vec<Value>, Vec<Value>) {
        let row = |(id, seen): (&String, &SpaceSeen)| {
            let mut row = json!({"id": id, "name": seen.name});
            if seen.group {
                row["group"] = json!(true);
            }
            row
        };
        let held = self
            .spaces
            .iter()
            .filter(|(_, s)| s.held)
            .map(row)
            .collect();
        let syncing = self
            .spaces
            .iter()
            .filter(|(_, s)| !s.held)
            .map(row)
            .collect();
        (held, syncing)
    }
}

impl SpaceChange {
    /// The change's event; `reason` is the `space_left` reason the host found.
    pub fn event(&self, reason: Option<&str>) -> Value {
        let (name, space, seen) = match self {
            Self::Joined { space, seen } => ("space_joined", space, seen),
            Self::Synced { space, seen } => ("space_synced", space, seen),
            Self::Left { space, seen } => ("space_left", space, seen),
        };
        let mut fields = json!({"space": space, "name": seen.name, "group": seen.group});
        match self {
            Self::Joined { seen, .. } => fields["synced"] = json!(seen.held),
            Self::Left { .. } => fields["reason"] = json!(reason.unwrap_or("removed")),
            Self::Synced { .. } => {}
        }
        crate::protocol::event(name, fields)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(held: &[&str], syncing: &[&str]) -> Value {
        json!({
            "spaces": held.iter().map(|id| json!({"spaceId": id, "name": id.to_uppercase(), "isMember": true})).collect::<Vec<_>>(),
            "syncing": syncing.iter().map(|id| json!({"spaceId": id, "name": null})).collect::<Vec<_>>(),
        })
    }

    fn names(changes: &[SpaceChange]) -> Vec<String> {
        changes
            .iter()
            .map(|change| {
                let event = change.event(None);
                format!(
                    "{} {}",
                    event["event"].as_str().unwrap(),
                    event["space"].as_str().unwrap()
                )
            })
            .collect()
    }

    #[test]
    fn joins_syncs_and_leaves_follow_the_list() {
        let mut tracker = SpaceTracker::default();
        tracker.reset(Some(read_spaces(&answer(&["a"], &["b"]), |_| false)));
        assert!(
            tracker
                .diff(read_spaces(&answer(&["a"], &["b"]), |_| false))
                .is_empty()
        );
        // b arrives, c is joined with its state at once, a is left.
        let changes = tracker.diff(read_spaces(&answer(&["b", "c"], &[]), |_| false));
        assert_eq!(
            names(&changes),
            vec![
                "space_left a",
                "space_synced b",
                "space_joined c",
                "space_synced c"
            ]
        );
        // d appears while being fetched, then arrives.
        let changes = tracker.diff(read_spaces(&answer(&["b", "c"], &["d"]), |_| false));
        assert_eq!(names(&changes), vec!["space_joined d"]);
        assert_eq!(changes[0].event(None)["synced"], false);
        let changes = tracker.diff(read_spaces(&answer(&["b", "c", "d"], &[]), |_| false));
        assert_eq!(names(&changes), vec!["space_synced d"]);
    }

    #[test]
    fn a_non_member_row_counts_as_left_and_held_rooms_are_skipped() {
        let mut tracker = SpaceTracker::default();
        tracker.reset(Some(read_spaces(&answer(&["a", "b"], &[]), |_| false)));
        let mut now = answer(&["a", "b", "p"], &[]);
        now["spaces"][1]["isMember"] = json!(false);
        let changes = tracker.diff(read_spaces(&now, |id| id == "p"));
        assert_eq!(names(&changes), vec!["space_left b"]);
        assert_eq!(changes[0].event(Some("banned"))["reason"], "banned");
        // The held room is joined once it is released.
        let changes = tracker.diff(read_spaces(&answer(&["a", "p"], &[]), |_| false));
        assert_eq!(names(&changes), vec!["space_joined p", "space_synced p"]);
    }

    #[test]
    fn an_unread_baseline_makes_the_next_look_the_baseline() {
        let mut tracker = SpaceTracker::default();
        tracker.reset(None);
        assert!(
            tracker
                .diff(read_spaces(&answer(&["a", "b"], &[]), |_| false))
                .is_empty()
        );
        let changes = tracker.diff(read_spaces(&answer(&["a"], &[]), |_| false));
        assert_eq!(names(&changes), vec!["space_left b"]);
    }

    #[test]
    fn the_summary_splits_held_and_syncing_spaces() {
        let mut tracker = SpaceTracker::default();
        let mut list = answer(&["a"], &["b"]);
        list["spaces"]
            .as_array_mut()
            .unwrap()
            .push(json!({"spaceId": "g", "name": "Group", "isGroup": true}));
        tracker.reset(Some(read_spaces(&list, |_| false)));
        let (held, syncing) = tracker.summary();
        assert_eq!(
            held,
            vec![
                json!({"id": "a", "name": "A"}),
                json!({"id": "g", "name": "Group", "group": true})
            ]
        );
        assert_eq!(syncing, vec![json!({"id": "b", "name": null})]);
    }
}
