//! #220: stable `#channel`, `@person` and `@role` references in Space and
//! group messages (`hub_core::channel_message_payload`'s "References").
//!
//! **Authoring** ([`author_text_refs`]). The composer hands the text with
//! the references it found, as byte ranges. Each must be usable in the text
//! and name something the author may name now: a live channel of this Space
//! it reads, a current member, a standing role. Any other is dropped and its
//! span stays plain text, except for a channel the author has lost access
//! to since picking it. A mention of a private channel is rewritten to
//! [`CHANNEL_REF_NEUTRAL`] before anything is signed, so no private
//! channel's name is ever written into a message: this runs here, in Rust,
//! so that no frontend bug can leak one.
//!
//! **Reading** ([`ScopedRoomUseCases::shown_refs`], then [`compose`]). Each
//! reader resolves each usable reference against what it may see: a channel
//! it reads shows as `#<current name>`, any other channel (deleted, private
//! to it, of no Space it knows) as [`CHANNEL_REF_NEUTRAL`] with no id, so the
//! reader learns neither its name nor whether it exists; a person shows
//! under the name this device holds for them, a role under its current name,
//! and either keeps its span as written when there is none. The word
//! filter's mask applies to the text outside the references (a name is no
//! message text), and the result is the shown text plus each reference's
//! range in it. Everything that reads message text as plain text -- reply
//! excerpts, search, pins -- reads that shown text. A lookup per reference:
//! no per-member work.

use hub_core::{
    channel_message_payload::{
        CHANNEL_REF_NEUTRAL, ChannelMessagePayloadExt, TextRef, TextRefTarget, valid_text_refs,
    },
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room_scoped_control::RoomChannelType,
};
use hub_room::GovernanceState;

use super::{ScopedRoomUseCases, member_profiles};

/// One reference of a message as this reader sees it: a byte range of the
/// shown text ([`super::ScopedMessageView`]'s) and what it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedTextReference {
    pub start: usize,
    pub end: usize,
    pub target: ScopedTextReferenceTarget,
}

/// What a shown reference names, as far as this reader may know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopedTextReferenceTarget {
    /// A channel this reader reads, shown under its current name.
    Channel {
        channel_id: RoomChannelId,
        channel_type: RoomChannelType,
    },
    /// A channel this reader may not see, or that is gone: shown as
    /// [`CHANNEL_REF_NEUTRAL`], and its id withheld.
    UnknownChannel,
    /// A person; `named` when shown under the name this device holds for
    /// them, else the span reads as its author wrote it.
    Member { account_id: AccountId, named: bool },
    /// A standing role, shown under its current name.
    Role { role_id: RoomOperationId },
    /// A role that stands no more: the span reads as its author wrote it.
    UnknownRole,
}

/// One usable reference of a wire text and what this reader shows for it:
/// `replacement` over the wire span `start..end`, `None` to keep the span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ShownRef {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) replacement: Option<String>,
    pub(super) target: ScopedTextReferenceTarget,
}

/// The author's side (see the module doc): `text` with every mention of a
/// private channel rewritten to [`CHANNEL_REF_NEUTRAL`], and the references
/// of `refs` that `author` may make in `state`, in that text, ascending.
/// `refs` are byte ranges of `text`; an unusable or overlapping one, and one
/// naming what the author may not name, is dropped. A private channel's
/// reference is kept only in that channel's own messages: posted elsewhere
/// it would carry its id to readers who cannot see the channel, so only the
/// neutral text remains. The rewrite never adds a character, so the text
/// stays within its character bound.
pub(super) fn author_text_refs(
    state: &GovernanceState,
    author: AccountId,
    posted_in: RoomChannelId,
    text: &str,
    refs: &[TextRef],
) -> (String, Vec<TextRef>) {
    let mut ordered: Vec<TextRef> = refs
        .iter()
        .copied()
        .filter(|reference| reference.fits(text))
        .collect();
    ordered.sort_by_key(|reference| reference.start);
    let mut shown = String::with_capacity(text.len());
    let mut kept = Vec::with_capacity(ordered.len());
    let mut at = 0;
    for reference in ordered {
        if reference.start < at {
            continue;
        }
        let mut keep = true;
        let rewrite = match reference.target {
            TextRefTarget::Channel(channel_id) => {
                if state.channel(channel_id).is_none() {
                    continue;
                }
                // Archive or revocation can race a queued send. Dropping the
                // ID must not turn its previously private name into plaintext.
                let readable = reads_channel(state, author, channel_id);
                let redact = !readable || state.is_private(channel_id);
                keep = readable && (!redact || channel_id == posted_in);
                redact
            }
            TextRefTarget::Member(account_id) => {
                if !state.is_member(account_id) {
                    continue;
                }
                false
            }
            TextRefTarget::Role(role_id) => {
                if state.role(role_id).is_none() {
                    continue;
                }
                false
            }
        };
        shown.push_str(&text[at..reference.start]);
        let start = shown.len();
        if rewrite {
            shown.push_str(CHANNEL_REF_NEUTRAL);
        } else {
            shown.push_str(&text[reference.start..reference.end]);
        }
        if keep {
            kept.push(TextRef {
                start,
                end: shown.len(),
                target: reference.target,
            });
        }
        at = reference.end;
    }
    shown.push_str(&text[at..]);
    (shown, kept)
}

/// Whether `account_id` reads `channel_id` now: a live channel of a live
/// Space, which it may access and whose history it reads -- the same test
/// as the channel list.
fn reads_channel(
    state: &GovernanceState,
    account_id: AccountId,
    channel_id: RoomChannelId,
) -> bool {
    !state.is_archived()
        && state
            .channel(channel_id)
            .is_some_and(|channel| channel.archived.is_none())
        && state.channel_access(account_id, channel_id).is_some()
        && state.channel_history(account_id, channel_id).is_some()
}

impl ScopedRoomUseCases {
    /// What `reader` shows for each usable reference of `ext` in the wire
    /// `text` of a message of `room_id` (see the module doc). One lookup per
    /// reference, the people's names in one read of the names cache.
    pub(super) fn shown_refs(
        &self,
        state: &GovernanceState,
        room_id: RoomId,
        reader: AccountId,
        text: &str,
        ext: &ChannelMessagePayloadExt,
    ) -> Vec<ShownRef> {
        let refs = valid_text_refs(text, ext);
        if refs.is_empty() {
            return Vec::new();
        }
        let names = member_profiles::member_display_names(
            &self.app,
            room_id,
            state,
            reader,
            refs.iter().filter_map(|reference| match reference.target {
                TextRefTarget::Member(account_id) => Some(account_id),
                _ => None,
            }),
        );
        refs.into_iter()
            .map(|reference| {
                let (replacement, target) = match reference.target {
                    TextRefTarget::Channel(channel_id) => match state.channel(channel_id) {
                        Some(channel) if reads_channel(state, reader, channel_id) => (
                            Some(format!("#{}", channel.name.as_str())),
                            ScopedTextReferenceTarget::Channel {
                                channel_id,
                                channel_type: channel.channel_type,
                            },
                        ),
                        _ => (
                            Some(CHANNEL_REF_NEUTRAL.to_owned()),
                            ScopedTextReferenceTarget::UnknownChannel,
                        ),
                    },
                    TextRefTarget::Member(account_id) => match names.get(&account_id) {
                        Some(name) => (
                            Some(format!("@{name}")),
                            ScopedTextReferenceTarget::Member {
                                account_id,
                                named: true,
                            },
                        ),
                        None => (
                            None,
                            ScopedTextReferenceTarget::Member {
                                account_id,
                                named: false,
                            },
                        ),
                    },
                    TextRefTarget::Role(role_id) => match state.role(role_id) {
                        Some(role) => (
                            Some(format!("@{}", role.name.as_str())),
                            ScopedTextReferenceTarget::Role { role_id },
                        ),
                        None => (None, ScopedTextReferenceTarget::UnknownRole),
                    },
                };
                ShownRef {
                    start: reference.start,
                    end: reference.end,
                    replacement,
                    target,
                }
            })
            .collect()
    }
}

/// The shown text of the wire `text`: each byte range of `mask` outside the
/// references -- merged where they overlap or touch, and cut where a
/// reference the reader can replace interrupts them -- replaced by `***`,
/// and each of `refs` (ascending, never overlapping) by its replacement, with
/// each reference's range in the result. A reference the reader holds no
/// replacement for is masked over its whole raw span when any mask touches
/// it, so a filtered word cannot hide inside an unknown name.
pub(super) fn compose(
    text: &str,
    mask: &[(usize, usize)],
    refs: &[ShownRef],
) -> (String, Vec<ScopedTextReference>) {
    let mut ranges = mask.to_vec();
    ranges.sort_unstable();
    let mut merged = merge_ranges(ranges);
    // An unknown reference cannot stay out of a mask: its raw span is masked
    // whole, so `*** ` never leaves the filtered word around it.
    for reference in refs
        .iter()
        .filter(|reference| reference.replacement.is_none())
    {
        if merged
            .iter()
            .any(|(start, end)| *start < reference.end && reference.start < *end)
        {
            merged.push((reference.start, reference.end));
        }
    }
    merged.sort_unstable();
    let merged = merge_ranges(merged);
    // A mask never covers a reference the reader can replace: cut each range
    // around those spans.
    let mut masks = Vec::with_capacity(merged.len());
    for (mut start, end) in merged {
        for reference in refs
            .iter()
            .filter(|reference| reference.replacement.is_some())
        {
            if reference.end <= start || reference.start >= end {
                continue;
            }
            if reference.start > start {
                masks.push((start, reference.start));
            }
            start = start.max(reference.end);
        }
        if start < end {
            masks.push((start, end));
        }
    }
    let masked = |reference: &ShownRef| {
        masks
            .iter()
            .any(|(start, end)| *start <= reference.start && reference.end <= *end)
    };
    let mut pieces: Vec<(usize, usize, Option<usize>)> = masks
        .iter()
        .map(|(start, end)| (*start, *end, None))
        .collect();
    for (index, reference) in refs.iter().enumerate() {
        if reference.replacement.is_some() || !masked(reference) {
            pieces.push((reference.start, reference.end, Some(index)));
        }
    }
    pieces.sort_unstable();
    let mut out = String::with_capacity(text.len());
    let mut shown = Vec::with_capacity(refs.len());
    let mut at = 0;
    for (start, end, reference) in pieces {
        if start < at {
            continue;
        }
        out.push_str(&text[at..start]);
        match reference {
            None => out.push_str("***"),
            Some(index) => {
                let reference = &refs[index];
                let start = out.len();
                match &reference.replacement {
                    Some(replacement) => out.push_str(replacement),
                    None => out.push_str(&text[reference.start..reference.end]),
                }
                shown.push(ScopedTextReference {
                    start,
                    end: out.len(),
                    target: reference.target.clone(),
                });
            }
        }
        at = end;
    }
    out.push_str(&text[at..]);
    (out, shown)
}

/// `ranges` sorted by start, with every overlap or touch joined.
fn merge_ranges(ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}
