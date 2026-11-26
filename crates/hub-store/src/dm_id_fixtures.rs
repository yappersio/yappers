//! A1 test fixtures: delivery ids bound to their author by a fixture salt, and fixture
//! bodies that carry the salt their id was bound with.
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DIRECT_MESSAGE_CONTENT_TYPE,
        DIRECT_MESSAGE_GIF_CONTENT_TYPE, DirectMessage, DirectMessageAttachments, DirectMessageGif,
    },
    ids::{AccountId, DeliveryId},
    wire::ActivityDirection,
};

/// A1: the id salt fixture `marker` stands for.
pub fn fixture_salt(marker: u8) -> hub_core::direct_message::DeliveryIdSalt {
    [marker; 16]
}

/// The salt of every delivery id a test bound, so a fixture body can carry it. Shared by every
/// thread: an async test's steps may run on any worker, and a bound id is the same everywhere.
static BOUND_SALTS: std::sync::LazyLock<
    std::sync::Mutex<
        std::collections::HashMap<
            DeliveryId,
            (AccountId, hub_core::direct_message::DeliveryIdSalt),
        >,
    >,
> = std::sync::LazyLock::new(Default::default);

fn bound_salt(
    delivery_id: DeliveryId,
) -> Option<(AccountId, hub_core::direct_message::DeliveryIdSalt)> {
    BOUND_SALTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&delivery_id)
        .copied()
}

/// A1: the delivery id `author`'s message with `salt` carries; remembered for [`salted`].
pub fn bound_id_with_salt(
    author: AccountId,
    salt: hub_core::direct_message::DeliveryIdSalt,
) -> DeliveryId {
    let id = hub_core::direct_message::dm_delivery_id(author, &salt);
    BOUND_SALTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(id, (author, salt));
    id
}

/// A1: a fixture packet's delivery id from `delivery`: bound to `author` for a
/// message-creating `content_type`, the bytes themselves for any other.
pub fn fixture_delivery(author: AccountId, content_type: &str, delivery: [u8; 16]) -> DeliveryId {
    if matches!(
        content_type,
        DIRECT_MESSAGE_CONTENT_TYPE
            | DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE
            | DIRECT_MESSAGE_GIF_CONTENT_TYPE
    ) {
        bound_id_with_salt(author, delivery)
    } else {
        DeliveryId::from_bytes(delivery)
    }
}

/// A1: the delivery id `author`'s fixture message `marker` carries.
pub fn bound_id(author: AccountId, marker: u8) -> DeliveryId {
    bound_id_with_salt(author, fixture_salt(marker))
}

/// A1: `plaintext` carrying the salt `delivery_id` was bound with, so a message-creating
/// fixture body matches its id. A body of an id no test bound, any other content type and a
/// malformed body are returned as they are.
pub fn salted(delivery_id: DeliveryId, content_type: &str, plaintext: &[u8]) -> Vec<u8> {
    match bound_salt(delivery_id) {
        Some((_, salt)) => resalted(content_type, plaintext, salt),
        None => plaintext.to_vec(),
    }
}

/// The side that wrote the fixture message `delivery_id` in `account`'s conversation with
/// `peer`: `RECEIVED` when a test bound it to the peer, `SENT` otherwise.
pub fn fixture_side(peer: AccountId, delivery_id: DeliveryId) -> ActivityDirection {
    match bound_salt(delivery_id) {
        Some((author, _)) if author == peer => ActivityDirection::RECEIVED,
        _ => ActivityDirection::SENT,
    }
}

/// `plaintext` of `content_type` with its id salt replaced by `salt`.
pub fn resalted(
    content_type: &str,
    plaintext: &[u8],
    salt: hub_core::direct_message::DeliveryIdSalt,
) -> Vec<u8> {
    fn swap<T: hub_core::codec::CanonicalBody>(
        plaintext: &[u8],
        set: impl FnOnce(&mut T),
    ) -> Option<Vec<u8>> {
        let mut body = decode_canonical_body::<T>(plaintext).ok()?;
        set(&mut body);
        encode_canonical_body(&body).ok()
    }
    match content_type {
        DIRECT_MESSAGE_CONTENT_TYPE => swap::<DirectMessage>(plaintext, |body| body.id_salt = salt),
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE => {
            swap::<DirectMessageAttachments>(plaintext, |body| body.id_salt = salt)
        }
        DIRECT_MESSAGE_GIF_CONTENT_TYPE => {
            swap::<DirectMessageGif>(plaintext, |body| body.id_salt = salt)
        }
        _ => None,
    }
    .unwrap_or_else(|| plaintext.to_vec())
}
