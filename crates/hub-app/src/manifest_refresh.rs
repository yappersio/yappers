use hub_core::ids::{AccountId, GovernanceOpId, ManifestId};
use hub_viewbase::validate_complete_governance;

use crate::{AccountRebuildError, HubApp, SyncAuthorityStateError, rebuild::load_governance};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrentAccountAuthorityReport {
    pub account_id: AccountId,
    pub manifest_id: ManifestId,
    pub governance_frontier: Vec<GovernanceOpId>,
}

impl HubApp {
    pub fn rebuild_current_account_authority(
        &self,
        account_id: AccountId,
    ) -> Result<CurrentAccountAuthorityReport, CurrentAccountAuthorityError> {
        let loaded = load_governance(&self.store, account_id)?;
        let governance = validate_complete_governance(account_id, &loaded.operations)
            .map_err(AccountRebuildError::from)?;
        if governance.reduction().governance_heads != loaded.frontier {
            return Err(CurrentAccountAuthorityError::InvalidGovernance);
        }
        let authority = governance
            .authority_snapshot()
            .map_err(|_| CurrentAccountAuthorityError::InvalidGovernance)?;
        let manifest_id = authority.manifest().manifest_id;
        self.install_authority_snapshot(authority, &loaded.frontier)?;
        Ok(CurrentAccountAuthorityReport {
            account_id,
            manifest_id,
            governance_frontier: loaded.frontier,
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CurrentAccountAuthorityError {
    #[error("durable governance cannot produce one complete current authority")]
    InvalidGovernance,
    #[error(transparent)]
    Rebuild(#[from] AccountRebuildError),
    #[error(transparent)]
    Authority(#[from] SyncAuthorityStateError),
}
