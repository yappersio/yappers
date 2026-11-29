//! Current discovery payloads use canonical bytes inside the retained lookup envelope.
//! Space invite/join link payloads retain their existing Base64URL representation.
use super::ShortCodeUseError;
use crate::scoped_invite_link::SCOPED_INVITE_LINK_PREFIX;
use crate::scoped_join_link::SCOPED_JOIN_LINK_PREFIX;
use data_encoding::BASE64URL_NOPAD;
use hub_core::friend_invite::{FRIEND_INVITE_PREFIX, FriendInvite};
use hub_crypto::{SHORT_CODE_MAX_TICKET_BYTES, ShortTicketKind};

const fn ticket_prefix(kind: ShortTicketKind) -> &'static str {
    match kind {
        ShortTicketKind::FriendInvite => FRIEND_INVITE_PREFIX,
        ShortTicketKind::SpaceInvite => SCOPED_INVITE_LINK_PREFIX,
        ShortTicketKind::SpaceJoin => SCOPED_JOIN_LINK_PREFIX,
        // A retirement stands for no link; a pairing code and a bot add code
        // carry their own canonical bodies.
        ShortTicketKind::Retired | ShortTicketKind::Pairing | ShortTicketKind::BotAdd => "",
    }
}

/// Friend payloads are canonical discovery; Space payloads retain their binary link body.
pub(super) fn ticket_binary(
    kind: ShortTicketKind,
    text: &str,
) -> Result<Vec<u8>, ShortCodeUseError> {
    if kind == ShortTicketKind::FriendInvite {
        return FriendInvite::parse(text)
            .map(|invite| invite.discovery_bytes().to_vec())
            .map_err(invite_parse_error);
    }
    let body = text
        .strip_prefix(ticket_prefix(kind))
        .ok_or(ShortCodeUseError::TicketMalformed)?;
    let binary = BASE64URL_NOPAD
        .decode(body.as_bytes())
        .map_err(|_| ShortCodeUseError::TicketMalformed)?;
    if binary.is_empty() || binary.len() > SHORT_CODE_MAX_TICKET_BYTES {
        return Err(ShortCodeUseError::TooLarge);
    }
    Ok(binary)
}

/// The text form of `binary`, of `kind`.
pub(super) fn ticket_text(
    kind: ShortTicketKind,
    binary: &[u8],
) -> Result<String, ShortCodeUseError> {
    if kind == ShortTicketKind::FriendInvite {
        return discovery_invite(binary).map(|invite| invite.encode());
    }
    Ok(format!(
        "{}{}",
        ticket_prefix(kind),
        BASE64URL_NOPAD.encode(binary)
    ))
}

pub(super) fn discovery_invite(payload: &[u8]) -> Result<FriendInvite, ShortCodeUseError> {
    let discovery = hub_core::codec::decode_canonical_body::<
        hub_core::mailbox::request::FriendDiscovery,
    >(payload)
    .map_err(invite_body_error)?;
    FriendInvite::new(&discovery).map_err(invite_parse_error)
}

pub(super) fn invite_body_error(error: hub_core::codec::CanonicalWireError) -> ShortCodeUseError {
    match error {
        hub_core::codec::CanonicalWireError::Unknown(_) => ShortCodeUseError::UnsupportedDiscovery,
        _ => ShortCodeUseError::TicketMalformed,
    }
}

fn invite_parse_error(error: hub_core::friend_invite::FriendInviteError) -> ShortCodeUseError {
    use hub_core::friend_invite::FriendInviteError;
    match error {
        FriendInviteError::UnsupportedFamily(_) => ShortCodeUseError::UnsupportedDiscovery,
        FriendInviteError::Canonical(error) => invite_body_error(error),
        _ => ShortCodeUseError::TicketMalformed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{codec::encode_canonical_body, mailbox::request::FriendDiscovery};
    use hub_store::mailbox::test_support::{Fixture, owner_image, owner_service};

    fn discovery() -> FriendDiscovery {
        let f = Fixture::new();
        let image = f
            .store
            .mailbox()
            .prepare_control_image(f.local.account(), owner_image(&f, 1, 1, 1), |_| {
                Some(owner_service().public_key())
            })
            .unwrap();
        f.store.mailbox().install_control_image(image).unwrap();
        crate::mailbox::codes::own_discovery(&f.store, f.local.account(), "Alice", |_| {
            Some(owner_service().public_key())
        })
        .unwrap()
    }

    #[test]
    fn friend_lookup_payload_is_exact_canonical_discovery() {
        let value = discovery();
        let exact = encode_canonical_body(&value).unwrap();
        let invite = FriendInvite::new(&value).unwrap();
        let payload = ticket_binary(ShortTicketKind::FriendInvite, &invite.encode()).unwrap();
        assert_eq!(payload, exact);
        assert_eq!(
            ticket_text(ShortTicketKind::FriendInvite, &payload).unwrap(),
            invite.encode()
        );
        let old_wrapper = BASE64URL_NOPAD
            .decode(
                invite
                    .encode()
                    .strip_prefix(FRIEND_INVITE_PREFIX)
                    .unwrap()
                    .as_bytes(),
            )
            .unwrap();
        assert!(discovery_invite(&old_wrapper).is_err());
    }

    #[test]
    fn critical_discovery_is_unsupported_and_ignorable_bytes_roundtrip() {
        let mut value = discovery();
        value.ext.unknown =
            postcard::from_bytes::<hub_core::codec::OpaqueExtensions>(&[3, 5, 1, 9])
                .unwrap()
                .unknown;
        let critical = encode_canonical_body(&value).unwrap();
        assert_eq!(
            discovery_invite(&critical),
            Err(ShortCodeUseError::UnsupportedDiscovery)
        );
        value.ext.unknown =
            postcard::from_bytes::<hub_core::codec::OpaqueExtensions>(&[3, 2, 1, 9])
                .unwrap()
                .unknown;
        let future = encode_canonical_body(&value).unwrap();
        let invite = discovery_invite(&future).unwrap();
        assert_eq!(
            ticket_binary(ShortTicketKind::FriendInvite, &invite.encode()).unwrap(),
            future
        );
    }

    #[test]
    fn both_space_link_payloads_keep_their_existing_bytes() {
        for kind in [ShortTicketKind::SpaceInvite, ShortTicketKind::SpaceJoin] {
            let bytes = vec![1, 2, 3, 4];
            let text = ticket_text(kind, &bytes).unwrap();
            assert_eq!(ticket_binary(kind, &text).unwrap(), bytes);
        }
    }
}
