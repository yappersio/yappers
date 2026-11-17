//! Typed authority publication failures and bounded turn confirmations.
use super::{AuthorityError, FetchError, MailboxError};
/// Complete current authority publication remains separate from live-card routing.
#[derive(Debug, thiserror::Error)]
pub enum AuthorityPublishError {
    /// The exact original account opportunity is unavailable or exhausted.
    #[error(transparent)]
    Fetch(#[from] Box<FetchError>),
    /// Current local identity/control or frozen immutable pages changed.
    #[error(transparent)]
    Repository(#[from] Box<MailboxError>),
    /// Signed canonical stream or complete root governance verification failed.
    #[error(transparent)]
    Authority(#[from] Box<AuthorityError>),
    /// Current setup or remaining publication work needs a later opportunity.
    #[error("account authority publication is pending")]
    Pending,
    /// A committed own-authority union requires a newly prepared publication turn.
    #[error("own authority changed; publication remains pending")]
    AuthorityChanged,
    /// No permitted local key opened page zero; owner sync must supply current access.
    #[error("authority record is unreadable under the retained local keys")]
    Unreadable,
    /// An authenticated selector cannot advance its store counter.
    #[error("authority publication counter overflow")]
    CounterOverflow,
    /// The original supersession retention horizon could not be represented.
    #[error(transparent)]
    Retirement(#[from] hub_core::mailbox::storage_types::retirement::RetirementError),
}
impl From<FetchError> for AuthorityPublishError {
    fn from(error: FetchError) -> Self {
        Self::Fetch(Box::new(error))
    }
}
impl From<MailboxError> for AuthorityPublishError {
    fn from(error: MailboxError) -> Self {
        Self::Repository(Box::new(error))
    }
}
impl From<AuthorityError> for AuthorityPublishError {
    fn from(error: AuthorityError) -> Self {
        Self::Authority(Box::new(error))
    }
}
impl From<hub_core::codec::CanonicalWireError> for AuthorityPublishError {
    fn from(error: hub_core::codec::CanonicalWireError) -> Self {
        AuthorityError::from(error).into()
    }
}
impl From<hub_crypto::CryptoError> for AuthorityPublishError {
    fn from(error: hub_crypto::CryptoError) -> Self {
        AuthorityError::from(error).into()
    }
}
/// A store refusal stops this captured source until its local authority or credentials change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PublicationStop {
    Authentication,
    Malformed,
    Integrity,
}
/// One finite opportunity's actual service confirmations.
pub(crate) struct AuthorityPublishReport {
    /// Named current sources; no anonymous fallback is introduced.
    pub(crate) stores: usize,
    /// Sources whose current exact snapshot was confirmed during this opportunity.
    pub(crate) published: usize,
    /// Sources whose complete current recovery snapshot was confirmed in this opportunity.
    pub(crate) recovered: usize,
    /// Frozen pages with bound successful RecordPut replies.
    pub(crate) pages: usize,
    /// Actual kind-2 page acknowledgments, independent of policy/recovery, for service tests.
    #[cfg(test)]
    pub(crate) authority_pages: usize,
    /// Acknowledged grant continuation progressed without claiming publication complete.
    pub(crate) control_progress: bool,
    /// At least one authenticated current head requires current-authority acquisition.
    pub(crate) authority_changed: bool,
    /// An unreadable current source needs the existing owner credential sync/recovery path.
    pub(crate) owner_sync_needed: bool,
    /// A current head carried a union this device could not merge yet; another turn must read
    /// it again rather than leave the sibling's authority behind.
    pub(crate) union_pending: bool,
    /// Typed parked sources, without making the remaining stores terminal.
    pub(crate) stopped: Vec<(hub_core::mailbox::ids::StoreId, PublicationStop)>,
}
impl AuthorityPublishReport {
    /// Whether every named source supplied an actual current confirmation and no owner sync or
    /// authority union still waits.
    pub(crate) fn complete(&self) -> bool {
        self.stores > 0
            && self.stores == self.published
            && self.stores == self.recovered
            && !self.owner_sync_needed
            && !self.union_pending
    }
}

#[cfg(test)]
mod tests {
    use super::AuthorityPublishReport;

    /// A publication that confirmed every store but still waits for owner sync or a pending
    /// authority union is not complete: the next turn must read the authority record again.
    #[test]
    fn a_confirmed_turn_with_pending_authority_work_is_not_complete() {
        let report = |owner_sync_needed, union_pending| AuthorityPublishReport {
            stores: 1,
            published: 1,
            recovered: 1,
            pages: 0,
            #[cfg(test)]
            authority_pages: 0,
            control_progress: false,
            authority_changed: false,
            owner_sync_needed,
            union_pending,
            stopped: Vec::new(),
        };
        assert!(report(false, false).complete());
        assert!(!report(true, false).complete());
        assert!(!report(false, true).complete());
    }
}
