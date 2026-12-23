//! One permission model for everything an AI agent may do through a bot (decision, 2026-12-13):
//! every permission ([`Perm`]) is granted by a [`Scope`], and one function, [`allows`],
//! decides every call, so the engine, the event filter and the app's page never disagree.
//!
//! A scope is a list of [`Target`]s it includes and a list it excludes; a call is allowed when
//! some included target matches and no excluded one does. Targets name *where* (every DM, one
//! DM, every Space, one Space, one channel) or *who* (one person anywhere, members holding a
//! role in a Space, the bot's owner). Scopes combine by listing targets: "Space X except
//! #private" is `include [Space X]`, `exclude [Channel X/#private]`; "role Mods except Alice"
//! is `include [Role Mods]`, `exclude [Person Alice]`.
//!
//! - A "where" target matches the place of the call. `AllSpaces` and `Space` reach a private
//!   channel only when the access settings grant it (`all_channels`, `extra_channels`); a
//!   `Channel` target names one channel, private or not.
//! - A "who" target matches the call's actor: the author of a message read or delivered as an
//!   event, or the peer of a DM. A call with no actor (sending into a channel) matches no
//!   "who" target, except that a `Person` matches the DM with that person.
//! - An empty scope (the default for everything on a local bot) allows nothing.
use serde::{Deserialize, Serialize};

/// One thing a scope names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    /// Every DM (the bot's, or for the owner's grants the owner's).
    AllDms,
    /// The DM with this account.
    Dm {
        account: String,
    },
    /// Every Space the bot is in (each Space's AI consent still applies).
    AllSpaces,
    Space {
        space: String,
    },
    /// One channel of a Space, private or not.
    Channel {
        space: String,
        channel: String,
    },
    /// Members holding this role in this Space.
    Role {
        space: String,
        role: String,
    },
    /// This person, wherever they write (and the DM with them).
    Person {
        account: String,
    },
    /// The bot's owners and the account open in the desktop app.
    Owner,
}

/// What a permission is granted for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    #[serde(default)]
    pub include: Vec<Target>,
    #[serde(default)]
    pub exclude: Vec<Target>,
}

impl Scope {
    #[must_use]
    pub fn of(include: Vec<Target>) -> Self {
        Self {
            include,
            exclude: Vec::new(),
        }
    }

    /// Whether the scope grants anything at all.
    #[must_use]
    pub fn any(&self) -> bool {
        !self.include.is_empty()
    }

    /// Whether some included target could match inside `space` (a Space-wide, channel, role
    /// or person target), for listing the Space at all.
    #[must_use]
    pub fn reaches_space(&self, space: &str) -> bool {
        self.include.iter().any(|target| match target {
            Target::AllSpaces | Target::Person { .. } | Target::Owner => true,
            Target::Space { space: s }
            | Target::Channel { space: s, .. }
            | Target::Role { space: s, .. } => s == space,
            Target::AllDms | Target::Dm { .. } => false,
        }) && !self.exclude.contains(&Target::Space {
            space: space.to_owned(),
        })
    }

    /// Whether some included target could match a DM.
    #[must_use]
    pub fn reaches_dms(&self) -> bool {
        self.include.iter().any(|target| {
            matches!(
                target,
                Target::AllDms | Target::Dm { .. } | Target::Person { .. } | Target::Owner
            )
        })
    }

    /// Whether the scope names this channel explicitly (a private channel's only way in).
    #[must_use]
    pub fn names_channel(&self, space: &str, channel: &str) -> bool {
        self.include.iter().any(|target| {
            matches!(target, Target::Channel { space: s, channel: c } if s == space && c == channel)
        })
    }
}

/// Every permission a bot's agent may be granted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Perm {
    /// Read messages and members (Spaces, the bot's DMs).
    Read,
    /// Be woken by `wait_events` ("who may wake me").
    Wake,
    /// Send, reply, react, threads, polls, commands, moderation.
    Send,
    SendFile,
    /// List and post existing Yapps.
    Yapps,
    /// Create a Yapp from files and post it (or keep it in My Yapps).
    CreateYapp,
    /// Read the owner's own DMs (desktop).
    OwnerRead,
    /// Send in the owner's DMs, marked (desktop).
    OwnerReply,
}

impl Perm {
    pub const ALL: [Self; 8] = [
        Self::Read,
        Self::Wake,
        Self::Send,
        Self::SendFile,
        Self::Yapps,
        Self::CreateYapp,
        Self::OwnerRead,
        Self::OwnerReply,
    ];
}

/// Where a call acts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// A DM with this account.
    Dm(String),
    /// A whole Space (members, moderation, storage).
    Space(String),
    /// One channel of a Space.
    Channel {
        space: String,
        channel: String,
        private: bool,
    },
}

/// Who a call concerns: a message's author or a DM's peer, with their roles in the Space.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Actor {
    pub account: Option<String>,
    pub roles: Vec<String>,
    /// Whether `roles` is known; an actor whose roles could not be read never passes a scope
    /// that excludes a role in that Space (fail closed).
    pub roles_known: bool,
}

impl Actor {
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    /// An account whose roles do not matter here (a DM's peer).
    #[must_use]
    pub fn account(account: &str) -> Self {
        Self {
            account: Some(account.to_owned()),
            roles: Vec::new(),
            roles_known: true,
        }
    }

    /// A Space member, with their roles when the lookup answered (`None`: unknown).
    #[must_use]
    pub fn member(account: &str, roles: Option<Vec<String>>) -> Self {
        Self {
            account: Some(account.to_owned()),
            roles_known: roles.is_some(),
            roles: roles.unwrap_or_default(),
        }
    }
}

/// What a private channel needs besides an explicit `Channel` target.
#[derive(Clone, Copy, Debug, Default)]
pub struct Private<'a> {
    pub all_channels: bool,
    pub extra_channels: &'a [String],
}

fn matches(
    target: &Target,
    place: &Place,
    actor: &Actor,
    owners: &[String],
    private: Private<'_>,
    who_may_enter: bool,
) -> bool {
    let space_of = |space: &str| match place {
        Place::Space(s) => s == space,
        Place::Channel { space: s, .. } => s == space,
        Place::Dm(_) => false,
    };
    let actor_is = |account: &str| actor.account.as_deref() == Some(account);
    match target {
        Target::AllDms => matches!(place, Place::Dm(_)),
        Target::Dm { account } => matches!(place, Place::Dm(peer) if peer == account),
        Target::AllSpaces | Target::Space { .. } => {
            let in_space = match target {
                Target::Space { space } => space_of(space),
                _ => !matches!(place, Place::Dm(_)),
            };
            in_space
                && match place {
                    Place::Channel {
                        channel,
                        private: true,
                        ..
                    } => private.all_channels || private.extra_channels.contains(channel),
                    _ => true,
                }
        }
        Target::Channel { space, channel } => matches!(
            place,
            Place::Channel { space: s, channel: c, .. } if s == space && c == channel
        ),
        Target::Role { space, role } => {
            who_may_enter && space_of(space) && actor.roles.iter().any(|r| r == role)
        }
        Target::Person { account } => {
            (who_may_enter && actor_is(account))
                || matches!(place, Place::Dm(peer) if peer == account)
        }
        Target::Owner => {
            (who_may_enter && owners.iter().any(|owner| actor_is(owner)))
                || matches!(place, Place::Dm(peer) if owners.contains(peer))
        }
    }
}

/// The one decision: whether `scope` grants a call at `place` concerning `actor`.
///
/// A private channel admits a "who" target (person, role, owner) only through the same gate
/// as a Space-wide target, or when this scope names the channel: naming it in another
/// permission opens nothing here. An actor whose roles are unknown never passes a scope that
/// excludes a role in the place's Space.
#[must_use]
pub fn allows(
    scope: &Scope,
    place: &Place,
    actor: &Actor,
    owners: &[String],
    private: Private<'_>,
) -> bool {
    let who_may_enter = match place {
        Place::Channel {
            space,
            channel,
            private: true,
        } => {
            private.all_channels
                || private.extra_channels.contains(channel)
                || scope.names_channel(space, channel)
        }
        _ => true,
    };
    let space = match place {
        Place::Space(space) | Place::Channel { space, .. } => Some(space.as_str()),
        Place::Dm(_) => None,
    };
    let roles_unknown = actor.account.is_some() && !actor.roles_known;
    if roles_unknown
        && scope.exclude.iter().any(
            |target| matches!(target, Target::Role { space: s, .. } if Some(s.as_str()) == space),
        )
    {
        return false;
    }
    scope
        .include
        .iter()
        .any(|target| matches(target, place, actor, owners, private, who_may_enter))
        && !scope
            .exclude
            .iter()
            .any(|target| matches(target, place, actor, owners, private, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: &str = "s1";
    const OTHER: &str = "s2";

    fn channel(channel: &str, private: bool) -> Place {
        Place::Channel {
            space: S.into(),
            channel: channel.into(),
            private,
        }
    }

    fn person(account: &str, roles: &[&str]) -> Actor {
        Actor::member(
            account,
            Some(roles.iter().map(|r| (*r).to_owned()).collect()),
        )
    }

    /// The table: scope x place x actor -> allow.
    #[test]
    fn every_scope_decides_every_place_and_actor() {
        let owners = vec!["owner".to_owned()];
        let extra = vec!["granted".to_owned()];
        let none = Private::default();
        let granted = Private {
            all_channels: false,
            extra_channels: &extra,
        };
        let space_x_except_private = Scope {
            include: vec![Target::Space { space: S.into() }],
            exclude: vec![Target::Channel {
                space: S.into(),
                channel: "general".into(),
            }],
        };
        let mods_except_alice = Scope {
            include: vec![Target::Role {
                space: S.into(),
                role: "mods".into(),
            }],
            exclude: vec![Target::Person {
                account: "alice".into(),
            }],
        };
        let rows: Vec<(&str, Scope, Place, Actor, Private<'_>, bool)> = vec![
            (
                "empty scope",
                Scope::default(),
                channel("general", false),
                Actor::none(),
                none,
                false,
            ),
            (
                "all spaces, public channel",
                Scope::of(vec![Target::AllSpaces]),
                channel("general", false),
                Actor::none(),
                none,
                true,
            ),
            (
                "all spaces, private channel",
                Scope::of(vec![Target::AllSpaces]),
                channel("staff", true),
                Actor::none(),
                none,
                false,
            ),
            (
                "all spaces, private granted",
                Scope::of(vec![Target::AllSpaces]),
                channel("granted", true),
                Actor::none(),
                granted,
                true,
            ),
            (
                "all spaces, not a DM",
                Scope::of(vec![Target::AllSpaces]),
                Place::Dm("bob".into()),
                Actor::none(),
                none,
                false,
            ),
            (
                "all spaces, whole Space",
                Scope::of(vec![Target::AllSpaces]),
                Place::Space(S.into()),
                Actor::none(),
                none,
                true,
            ),
            (
                "one Space, other Space",
                Scope::of(vec![Target::Space { space: S.into() }]),
                Place::Space(OTHER.into()),
                Actor::none(),
                none,
                false,
            ),
            (
                "Space except a channel: that channel",
                space_x_except_private.clone(),
                channel("general", false),
                Actor::none(),
                none,
                false,
            ),
            (
                "Space except a channel: another",
                space_x_except_private,
                channel("random", false),
                Actor::none(),
                none,
                true,
            ),
            (
                "explicit private channel",
                Scope::of(vec![Target::Channel {
                    space: S.into(),
                    channel: "staff".into(),
                }]),
                channel("staff", true),
                Actor::none(),
                none,
                true,
            ),
            (
                "channel target, whole Space",
                Scope::of(vec![Target::Channel {
                    space: S.into(),
                    channel: "staff".into(),
                }]),
                Place::Space(S.into()),
                Actor::none(),
                none,
                false,
            ),
            (
                "all DMs",
                Scope::of(vec![Target::AllDms]),
                Place::Dm("bob".into()),
                person("bob", &[]),
                none,
                true,
            ),
            (
                "all DMs, not a channel",
                Scope::of(vec![Target::AllDms]),
                channel("general", false),
                person("bob", &[]),
                none,
                false,
            ),
            (
                "one DM, its peer",
                Scope::of(vec![Target::Dm {
                    account: "bob".into(),
                }]),
                Place::Dm("bob".into()),
                Actor::none(),
                none,
                true,
            ),
            (
                "one DM, another peer",
                Scope::of(vec![Target::Dm {
                    account: "bob".into(),
                }]),
                Place::Dm("carol".into()),
                Actor::none(),
                none,
                false,
            ),
            (
                "person: their message anywhere",
                Scope::of(vec![Target::Person {
                    account: "bob".into(),
                }]),
                channel("general", false),
                person("bob", &[]),
                none,
                true,
            ),
            (
                "person: someone else's message",
                Scope::of(vec![Target::Person {
                    account: "bob".into(),
                }]),
                channel("general", false),
                person("carol", &[]),
                none,
                false,
            ),
            (
                "person: their DM",
                Scope::of(vec![Target::Person {
                    account: "bob".into(),
                }]),
                Place::Dm("bob".into()),
                Actor::none(),
                none,
                true,
            ),
            (
                "person: no actor in a channel",
                Scope::of(vec![Target::Person {
                    account: "bob".into(),
                }]),
                channel("general", false),
                Actor::none(),
                none,
                false,
            ),
            (
                "role: a member holding it",
                mods_except_alice.clone(),
                channel("general", false),
                person("bob", &["mods"]),
                none,
                true,
            ),
            (
                "role: excluded member",
                mods_except_alice.clone(),
                channel("general", false),
                person("alice", &["mods"]),
                none,
                false,
            ),
            (
                "role: member without it",
                mods_except_alice.clone(),
                channel("general", false),
                person("carol", &[]),
                none,
                false,
            ),
            (
                "role: other Space",
                mods_except_alice,
                Place::Channel {
                    space: OTHER.into(),
                    channel: "general".into(),
                    private: false,
                },
                person("bob", &["mods"]),
                none,
                false,
            ),
            (
                "owner: the owner's message",
                Scope::of(vec![Target::Owner]),
                channel("general", false),
                person("owner", &[]),
                none,
                true,
            ),
            (
                "owner: the owner's DM",
                Scope::of(vec![Target::Owner]),
                Place::Dm("owner".into()),
                Actor::none(),
                none,
                true,
            ),
            (
                "owner: anyone else",
                Scope::of(vec![Target::Owner]),
                channel("general", false),
                person("bob", &[]),
                none,
                false,
            ),
            (
                "all DMs except one",
                Scope {
                    include: vec![Target::AllDms],
                    exclude: vec![Target::Dm {
                        account: "bob".into(),
                    }],
                },
                Place::Dm("bob".into()),
                person("bob", &[]),
                none,
                false,
            ),
            // Review finding 5: a who target passes the private gate too.
            (
                "person: private channel not granted",
                Scope::of(vec![Target::Person {
                    account: "bob".into(),
                }]),
                channel("staff", true),
                person("bob", &[]),
                none,
                false,
            ),
            (
                "person: private channel granted",
                Scope::of(vec![Target::Person {
                    account: "bob".into(),
                }]),
                channel("granted", true),
                person("bob", &[]),
                granted,
                true,
            ),
            (
                "person: private channel named here",
                Scope::of(vec![
                    Target::Person {
                        account: "bob".into(),
                    },
                    Target::Channel {
                        space: S.into(),
                        channel: "staff".into(),
                    },
                ]),
                channel("staff", true),
                person("bob", &[]),
                none,
                true,
            ),
            (
                "role: private channel not granted",
                Scope::of(vec![Target::Role {
                    space: S.into(),
                    role: "mods".into(),
                }]),
                channel("staff", true),
                person("bob", &["mods"]),
                none,
                false,
            ),
            (
                "owner: private channel not granted",
                Scope::of(vec![Target::Owner]),
                channel("staff", true),
                person("owner", &[]),
                none,
                false,
            ),
            // Review finding 8: unknown roles fail closed against a role exclusion.
            (
                "unknown roles, role excluded",
                Scope {
                    include: vec![Target::AllSpaces],
                    exclude: vec![Target::Role {
                        space: S.into(),
                        role: "mods".into(),
                    }],
                },
                channel("general", false),
                Actor::member("bob", None),
                none,
                false,
            ),
            (
                "unknown roles, no role excluded",
                Scope::of(vec![Target::AllSpaces]),
                channel("general", false),
                Actor::member("bob", None),
                none,
                true,
            ),
            (
                "unknown roles, exclusion elsewhere",
                Scope {
                    include: vec![Target::AllSpaces],
                    exclude: vec![Target::Role {
                        space: OTHER.into(),
                        role: "mods".into(),
                    }],
                },
                channel("general", false),
                Actor::member("bob", None),
                none,
                true,
            ),
        ];
        for (name, scope, place, actor, private, expected) in rows {
            assert_eq!(
                allows(&scope, &place, &actor, &owners, private),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn reach_answers_what_a_listing_may_show() {
        let scope = Scope::of(vec![Target::Channel {
            space: S.into(),
            channel: "c".into(),
        }]);
        assert!(scope.reaches_space(S) && !scope.reaches_space(OTHER) && !scope.reaches_dms());
        assert!(scope.names_channel(S, "c") && !scope.names_channel(S, "d"));
        assert!(Scope::of(vec![Target::Owner]).reaches_dms());
        assert!(!Scope::default().any());
        let json = serde_json::to_value(Scope::of(vec![Target::Dm {
            account: "a".into(),
        }]))
        .unwrap();
        assert_eq!(
            json["include"][0],
            serde_json::json!({"kind": "dm", "account": "a"})
        );
    }
}
