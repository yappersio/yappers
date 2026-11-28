use super::*;

/// The scoped room session frame kinds by wire tag. Every kind encodes as one uniform
/// (tag, slot0..slot3) 5-tuple so decoding never depends on Serde's own enum ordinal: the tag,
/// the kind's fields in order, then a zero-byte unit for each unused slot. A tag this build does
/// not know decodes as [`RoomScopedFrameKind::Unknown`] without reading past it.
macro_rules! frame_kinds {
    ($($tag:literal => $variant:ident $fields:tt),+ $(,)?) => {
        impl Serialize for RoomScopedFrameKind {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let mut tuple = serializer.serialize_tuple(5)?;
                let written = match self {
                    $(Self::$variant $fields => {
                        tuple.serialize_element(&($tag as u16))?;
                        frame_fields!(@serialize tuple $fields)
                    })+
                    Self::Unknown { tag } => {
                        tuple.serialize_element(tag)?;
                        0
                    }
                };
                for _ in written..4 {
                    tuple.serialize_element(&())?;
                }
                tuple.end()
            }
        }

        impl<'de> Deserialize<'de> for RoomScopedFrameKind {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct KindVisitor;
                impl<'de> Visitor<'de> for KindVisitor {
                    type Value = RoomScopedFrameKind;

                    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                        formatter.write_str(FRAME_KIND_EXPECTED)
                    }

                    fn visit_seq<A: SeqAccess<'de>>(
                        self,
                        mut sequence: A,
                    ) -> Result<Self::Value, A::Error> {
                        let tag = sequence
                            .next_element::<u16>()?
                            .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                        Ok(match tag {
                            $($tag => frame_fields!(@deserialize sequence $variant $fields),)+
                            tag if RETIRED_FRAME_KIND_TAGS.contains(&tag) => {
                                RoomScopedFrameKind::Unknown { tag }
                            }
                            tag => RoomScopedFrameKind::Unknown { tag },
                        })
                    }
                }
                deserializer.deserialize_tuple(5, KindVisitor)
            }
        }
    };
}

/// What [`frame_kinds!`] writes and reads for one kind's fields, braced or tuple-like.
macro_rules! frame_fields {
    (@serialize $tuple:ident { $($field:ident),* }) => {{
        #[allow(unused_mut)]
        let mut written = 0_usize;
        $($tuple.serialize_element($field)?; written += 1;)*
        written
    }};
    (@serialize $tuple:ident ( $($field:ident),* )) => {
        frame_fields!(@serialize $tuple { $($field),* })
    };
    (@deserialize $sequence:ident $variant:ident { $($field:ident),* }) => {{
        #[allow(unused_mut)]
        let mut slot = 0_usize;
        $(
            slot += 1;
            let $field = $sequence
                .next_element()?
                .ok_or_else(|| de::Error::invalid_length(slot, &FRAME_KIND_EXPECTED))?;
        )*
        frame_fields!(@pad $sequence slot);
        RoomScopedFrameKind::$variant { $($field),* }
    }};
    (@deserialize $sequence:ident $variant:ident ( $($field:ident),* )) => {{
        #[allow(unused_mut)]
        let mut slot = 0_usize;
        $(
            slot += 1;
            let $field = $sequence
                .next_element()?
                .ok_or_else(|| de::Error::invalid_length(slot, &FRAME_KIND_EXPECTED))?;
        )*
        frame_fields!(@pad $sequence slot);
        RoomScopedFrameKind::$variant($($field),*)
    }};
    (@pad $sequence:ident $slot:ident) => {
        for unused in ($slot + 1)..=4 {
            $sequence
                .next_element::<()>()?
                .ok_or_else(|| de::Error::invalid_length(unused, &FRAME_KIND_EXPECTED))?;
        }
    };
}

const FRAME_KIND_EXPECTED: &str = "a tagged scoped room session frame kind";

/// Frame tags retired with the never-served fetch kinds. They stay unknown on
/// decode and a later kind must take a fresh tag.
pub(crate) const RETIRED_FRAME_KIND_TAGS: [u16; 6] = [4, 5, 6, 7, 52, 53];

frame_kinds! {
    1 => Heads { scope, heads, page },
    2 => OpsPush { ops, objects, ext },
    3 => WantOps { operation_ids },
    // Tags 4, 5, 6 and 7 are retired and never reused: the never-served
    // support-fetch request/response, object-fetch and objects kinds.
    8 => JoinRequest (request, invite_operation_id),
    9 => JoinAccepted (operation),
    10 => Close { code, retry_after_ms },
    11 => AuthorityPage { commitment, envelopes, page_index, last },
    12 => AttachmentPermitRequest { origin_operation_id, nonce, chunk_ranges },
    13 => AttachmentPermitResponse { origin_operation_id, nonce, result },
    14 => JoinLinkRequest { display_name, ext },
    15 => JoinLinkResponse { result },
    16 => AuthorityRequest { account_id, nonce },
    17 => AuthorityResponsePage { account_id, nonce, page },
    18 => AuthorityUnavailable { account_id, nonce },
    19 => GossipPush { topic, entries, objects },
    20 => GossipIHave { topic, announcements },
    21 => GossipGraft { topic, operation_id, round },
    22 => GossipPrune { topic },
    23 => HeadsDigest { topic, digest, request },
    24 => VoiceState { topic, states },
    25 => VoiceStateRequest { topic },
    26 => OpsAdmitted { scope, operation_ids },
    27 => PresenceState { topic, states },
    28 => PresenceRequest { topic, with_last_seen, after },
    29 => Typing { topic, signal },
    30 => JoinAlreadyMember {},
    31 => MemberProfiles { topic, cards },
    33 => TopicPull (pull),
    34 => TopicPullEnd { topic, sent, complete },
    35 => Unsupported { kind },
    36 => PresencePush { topic, entries },
    37 => PresenceIHave { topic, announcements },
    38 => PresenceGraft { topic, state_id, round },
    39 => PresencePrune { topic },
    40 => PresenceRequestEnd { topic, next },
    41 => PresenceQuery { topic, accounts },
    42 => PresenceQueryAnswer { topic, online_count, online },
    43 => Viewing { topic, channel },
    44 => ViewersQuery { topic },
    45 => Viewers { topic, viewers },
    46 => MemberCardsRequest { topic, wanted },
    47 => MentionNotice { topic, operation_id },
    48 => ObjectHave { topic, objects },
    49 => KeyBundleFetch { hash, parts },
    50 => KeyBundlePart { hash, index, bytes },
    51 => CheckpointAttestations { topic, attestations },
    // Tags 52 and 53 are retired and never reused: the never-served checkpoint-page
    // request/response kinds.
    54 => HistoryPull (pull),
    55 => HistoryPage (page),
    56 => JoinRequestRelay { topic, entries, ext },
    57 => MemberInviteRequest { nonce },
    58 => MemberInviteResponse { nonce, invite },
    59 => KeyWanted { topic, epoch_id, device_id, device_generation },
    60 => ReactionStates { topic, states, next },
    61 => ReactionStatesWant { topic, targets, cursor, ext },
    // Polls: one poll's definition, a page of votes and its end, plus the
    // catch-up ask. Tags 70/71 stay open to older builds as unknown (69 is SoundHave).
    70 => PollStates { topic, poll },
    71 => PollStatesWant { topic, targets, cursor, ext },
    62 => ReportRelay { topic, entries, ext },
    63 => ReportStatusRelay { topic, entries, ext },
    64 => ReportReceipt { topic, reports, ext },
    65 => ReportExchange { topic, offers, want, ext },
    66 => AuthorityHeads { heads, ext },
    // #170: the member's sealed Space push registration and the waker's answer.
    67 => WakeRegister { revision, registration, ext },
    68 => WakeRegistered { room, revision, state, ext },
    69 => SoundHave { topic, sounds },
    // Yapps realtime in group and Space text channels.
    72 => AppLive { channel, instance, live_id, on },
    73 => AppLiveQuery { channel, instance },
    74 => AppLivePeers { channel, instance, accounts },
    75 => AppLiveData (frame),
    // Bot interactions: a member's press, choice or Yapp call, and the bot's reply.
    76 => BotInteraction (interaction),
    77 => BotInteractionReply (reply),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retired_frame_tags_stay_unknown() {
        for tag in RETIRED_FRAME_KIND_TAGS {
            let bytes = postcard::to_allocvec(&(tag, (), (), (), ())).unwrap();
            assert_eq!(
                postcard::from_bytes::<RoomScopedFrameKind>(&bytes).unwrap(),
                RoomScopedFrameKind::Unknown { tag },
                "tag {tag} must stay retired"
            );
        }
    }

    #[test]
    fn wake_registration_tags_round_trip() {
        let register = RoomScopedFrameKind::WakeRegister {
            revision: 5,
            registration: crate::space_wake::SealedSpaceWakeRegistration {
                version: crate::wire::WireVersion::new(),
                hpke_enc: [1; 32],
                ciphertext: crate::bounded::BoundedBytes::new(vec![2; 96]).unwrap(),
                signature: crate::wire::Ed25519Signature::from_bytes([3; 64]),
                ext: Default::default(),
            },
            ext: Default::default(),
        };
        let registered = RoomScopedFrameKind::WakeRegistered {
            room: crate::ids::RoomId::from_bytes([4; 32]),
            revision: 5,
            state: crate::space_wake::SpaceWakeRegisteredState::STORED,
            ext: Default::default(),
        };
        // M6: the open state registry and a zero stored revision are answers
        // this build must carry, not reject.
        let unknown = RoomScopedFrameKind::WakeRegistered {
            room: crate::ids::RoomId::from_bytes([4; 32]),
            revision: 0,
            state: crate::space_wake::SpaceWakeRegisteredState::from_code(9).unwrap(),
            ext: Default::default(),
        };
        for kind in [register, registered, unknown] {
            let bytes = postcard::to_allocvec(&kind).unwrap();
            assert_eq!(
                postcard::from_bytes::<RoomScopedFrameKind>(&bytes).unwrap(),
                kind
            );
        }
    }
}
