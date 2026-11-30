use std::io;

use hub_core::{
    ids::IrohEndpointId,
    push::{PushGatewayKeyId, PushRegistrationPlain},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PushUnsupported {
    NoNativePush = 0,
    Permission = 1,
    NoGateway = 2,
    MailboxNoPush = 3,
}

impl PushUnsupported {
    pub const fn reason(self) -> &'static str {
        match self {
            Self::NoNativePush => "no native push",
            Self::Permission => "permission",
            Self::NoGateway => "no gateway",
            Self::MailboxNoPush => "mailbox has no push",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PushState {
    #[default]
    Off,
    Pending,
    Registered,
    Unsupported(PushUnsupported),
    Failed(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushDefaultReason {
    Privacy,
    Desktop,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PushSnapshot {
    pub enabled: bool,
    pub explicit: Option<bool>,
    pub default_reason: PushDefaultReason,
    pub state: PushState,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastPushRegistration {
    pub mailbox_endpoint_id: IrohEndpointId,
    pub gateway_key_id: PushGatewayKeyId,
    pub token_hash: [u8; 32],
    pub at_ms: u64,
}

/// Tokens deliberately have no Debug implementation here and never enter a UI snapshot.
#[derive(Clone, Default)]
pub struct PushRecord {
    /// Persisted across restarts before sending either enable or disable.
    pub decision_version: u64,
    pub push_choice: Option<bool>,
    pub platform_tokens: Option<PushRegistrationPlain>,
    pub last_registered: Option<LastPushRegistration>,
    pub state: PushState,
    pub unregister_pending: bool,
}

type Saved = (
    u8,
    Option<bool>,
    Option<PushRegistrationPlain>,
    Option<(IrohEndpointId, PushGatewayKeyId, [u8; 32], u64)>,
    (u8, u8),
    bool,
    u64,
);

impl PushRecord {
    /// What a record that does not decode opens as: push off, with an unregister owed.
    #[must_use]
    pub fn damaged() -> Self {
        Self {
            push_choice: Some(false),
            unregister_pending: true,
            state: PushState::Off,
            ..Self::default()
        }
    }

    /// Private settings payload; the embedder persists it through its existing settings API.
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        let state: (u8, u8) = match self.state {
            PushState::Off => (0, 0),
            PushState::Pending => (1, 0),
            PushState::Registered => (2, 0),
            PushState::Failed(n) => (3, n),
            PushState::Unsupported(reason) => (4, reason as u8),
        };
        postcard::to_allocvec(&(
            1_u8,
            self.push_choice,
            &self.platform_tokens,
            self.last_registered.map(|r| {
                (
                    r.mailbox_endpoint_id,
                    r.gateway_key_id,
                    r.token_hash,
                    r.at_ms,
                )
            }),
            state,
            self.unregister_pending,
            self.decision_version,
        ))
        .map_err(io::Error::other)
    }

    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
        let (
            version,
            push_choice,
            platform_tokens,
            last,
            state,
            unregister_pending,
            decision_version,
        ): Saved = postcard::from_bytes(bytes).map_err(io::Error::other)?;
        if version > 1 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "push settings were written by a newer app; update the app",
            ));
        }
        if version != 1 {
            return Err(io::Error::other("unknown push settings version"));
        }
        if let Some(tokens) = &platform_tokens {
            tokens.validate_shape().map_err(io::Error::other)?;
        }
        let state = match state {
            (0, 0) => PushState::Off,
            (1, 0) => PushState::Pending,
            (2, 0) => PushState::Registered,
            (3, n @ 1..=8) => PushState::Failed(n),
            (4, n @ 0..=3) => PushState::Unsupported(match n {
                0 => PushUnsupported::NoNativePush,
                1 => PushUnsupported::Permission,
                2 => PushUnsupported::NoGateway,
                _ => PushUnsupported::MailboxNoPush,
            }),
            _ => return Err(io::Error::other("invalid push settings state")),
        };
        Ok(Self {
            decision_version,
            push_choice,
            platform_tokens,
            state,
            unregister_pending,
            last_registered: last.map(
                |(mailbox_endpoint_id, gateway_key_id, token_hash, at_ms)| LastPushRegistration {
                    mailbox_endpoint_id,
                    gateway_key_id,
                    token_hash,
                    at_ms,
                },
            ),
        })
    }
}

pub trait PushSettingsStorage: Send + Sync {
    fn load(&self) -> io::Result<Option<Vec<u8>>>;
    fn save(&self, bytes: &[u8]) -> io::Result<()>;
}

/// Desktop never registers; an explicit mobile preference overrides privacy/defaults.
pub const fn effective_push_setting(choice: Option<bool>, mobile: bool, privacy: bool) -> bool {
    mobile
        && match choice {
            Some(value) => value,
            None => !privacy,
        }
}
