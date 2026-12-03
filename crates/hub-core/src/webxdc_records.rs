//! Yapps formats beside the instance metadata (`crate::webxdc`): the app's [`AppMode`], the
//! carried state a compaction starts from, and the update pace every reader judges.
//!
//! # The forward rule
//!
//! Every Yapp (a DM or channel instance message, an app-room pin) names one [`AppMode`]. 0.0.2
//! runs exactly one, [`AppMode::SHARED`]. Any other value, today or later, is a mode this build
//! does not support: the instance is kept with all its data and shows "needs a newer version"
//! with Update, and never runs. Later builds add modes (ledger, host) as new values.

use serde::{Deserialize, Serialize};

use crate::ids::{ContentId, RoomOperationId};

/// The most bytes one carried state blob may hold (compaction): a phone holds it whole, and
/// it travels as one attachment.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const APP_CARRY_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// A Yapp's mode, one byte on the wire. Every value decodes; [`Self::is_supported`] says
/// whether this build runs it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AppMode(u8);

impl AppMode {
    /// The normal shared-state app: every member who may write in the chat writes state.
    pub const SHARED: Self = Self(0);

    #[must_use]
    pub const fn from_code(code: u8) -> Self {
        Self(code)
    }

    #[must_use]
    pub const fn code(self) -> u8 {
        self.0
    }

    /// Whether this build runs apps of this mode: only [`Self::SHARED`].
    #[must_use]
    pub const fn is_supported(self) -> bool {
        self.0 == Self::SHARED.0
    }
}

/// A state blob a compaction starts an epoch or instance from, as an app-room pin names it
/// (pin ext field 4): an attachment of the message `message`, `size` bytes whose BLAKE3 is
/// `hash`. Yappers never parses it beyond size and hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppCarry {
    pub message: RoomOperationId,
    pub hash: [u8; 32],
    pub size: u64,
}

impl AppCarry {
    pub fn validate_shape(&self) -> Result<(), AppCarryShapeError> {
        if all_zero(self.message.as_bytes()) || !valid_blob(&self.hash, self.size) {
            return Err(AppCarryShapeError::InvalidCarry);
        }
        Ok(())
    }
}

/// A state blob an instance message carries as a second attachment (DM body ext field 8,
/// channel message ext field 18): the attachment `content_id`, checked against `hash` and
/// `size` before the host hands it to the app as the instance's first update.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppCarryRef {
    pub content_id: ContentId,
    pub hash: [u8; 32],
    pub size: u64,
}

impl AppCarryRef {
    pub fn validate_shape(&self) -> Result<(), AppCarryShapeError> {
        if all_zero(self.content_id.as_bytes()) || !valid_blob(&self.hash, self.size) {
            return Err(AppCarryShapeError::InvalidCarry);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AppCarryShapeError {
    #[error("app carry names no message, content or hash, or its size is out of bounds")]
    InvalidCarry,
}

fn valid_blob(hash: &[u8; 32], size: u64) -> bool {
    !all_zero(hash) && size > 0 && size <= APP_CARRY_MAX_BYTES
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

/// One pace class of contract 4.5: a record has no effect when its author already has
/// `burst` effective records of the class signed within `burst * spacing_ms` before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppPace {
    pub burst: usize,
    pub spacing_ms: u64,
}

impl AppPace {
    /// The window the burst is counted over.
    #[must_use]
    pub const fn window_ms(self) -> u64 {
        self.burst as u64 * self.spacing_ms
    }

    /// Whether a record signed at `signed_at_ms` has no effect, given the signed times of
    /// its author's earlier effective records of the class, newest first.
    #[must_use]
    pub fn paced(self, signed_at_ms: u64, previous: &[u64]) -> bool {
        self.free_at(previous)
            .is_some_and(|free_at| signed_at_ms < free_at)
    }

    /// When the author's next record of the class has effect again: once the oldest of its
    /// last `burst` effective records leaves the window. `None` while it has fewer.
    #[must_use]
    pub fn free_at(self, previous: &[u64]) -> Option<u64> {
        previous
            .get(self.burst.checked_sub(1)?)
            .map(|oldest| oldest.saturating_add(self.window_ms()))
    }
}

/// `APP_UPDATE`: a burst of 60, then one a second.
pub const APP_UPDATE_PACE: AppPace = AppPace {
    burst: 60,
    spacing_ms: 1_000,
};
