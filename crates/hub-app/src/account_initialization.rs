use std::fmt;

use hub_core::{
    governance::GovernanceRefs,
    ids::{AccountId, IrohEndpointId, MailboxInboxId},
    manifest::{DirectAddresses, RelayUrls, TransportBindingUnsigned},
    wire::WireVersion,
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret, OsEntropy,
    VaultError, VaultPassword, VaultRecord,
};
use hub_store::{InitialIdentity, LocalIdentity, StoreError};
use hub_viewbase::ExternalContactEvidenceCatalog;
use zeroize::Zeroizing;

use crate::{AccountCoreRecoveryError, HubAccountRebuildError, HubApp, RebuildAccountViewError};

#[derive(Clone, Copy, Debug)]
pub enum InitialVaultProtector<'password> {
    WindowsUser,
    Password(&'password VaultPassword),
}

pub struct InitializedAccount {
    identity: LocalIdentity,
    backup_words: Option<Zeroizing<String>>,
}

impl InitializedAccount {
    #[must_use]
    pub const fn identity(&self) -> LocalIdentity {
        self.identity
    }

    #[must_use]
    pub fn backup_words(&self) -> Option<&str> {
        self.backup_words.as_ref().map(|words| words.as_str())
    }

    #[must_use]
    pub fn has_backup_words(&self) -> bool {
        self.backup_words.is_some()
    }
}

impl fmt::Debug for InitializedAccount {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("InitializedAccount")
            .field("identity", &self.identity)
            .field(
                "backup_words",
                &self.backup_words.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

#[derive(Debug)]
pub enum AccountInitializationOutcome {
    Ready(InitializedAccount),
    RecoveryRequired {
        account: InitializedAccount,
        error: LocalAccountActivationError,
    },
}

impl AccountInitializationOutcome {
    #[must_use]
    pub const fn account(&self) -> &InitializedAccount {
        match self {
            Self::Ready(account) | Self::RecoveryRequired { account, .. } => account,
        }
    }

    #[must_use]
    pub const fn is_ready(&self) -> bool {
        matches!(self, Self::Ready(_))
    }

    #[must_use]
    pub const fn recovery_error(&self) -> Option<&LocalAccountActivationError> {
        match self {
            Self::Ready(_) => None,
            Self::RecoveryRequired { error, .. } => Some(error),
        }
    }

    #[must_use]
    pub fn into_account(self) -> InitializedAccount {
        match self {
            Self::Ready(account) | Self::RecoveryRequired { account, .. } => account,
        }
    }
}

impl HubApp {
    pub fn create_account(
        &self,
        protector: InitialVaultProtector<'_>,
    ) -> Result<AccountInitializationOutcome, AccountInitializationError> {
        let mut entropy = OsEntropy;
        self.create_account_with_entropy(protector, &mut entropy)
    }

    pub fn import_account(
        &self,
        words: &str,
        protector: InitialVaultProtector<'_>,
    ) -> Result<AccountInitializationOutcome, AccountInitializationError> {
        let mnemonic = AccountMnemonic::import(words)?;
        let mut entropy = OsEntropy;
        self.initialize_account(mnemonic, protector, false, false, &mut entropy)
    }

    pub fn activate_local_account(
        &self,
    ) -> Result<Option<LocalIdentity>, LocalAccountActivationError> {
        let Some(identity) = self.store().local_identity()? else {
            return Ok(None);
        };
        self.activate_account(identity.account_id())?;
        Ok(Some(identity))
    }

    fn create_account_with_entropy(
        &self,
        protector: InitialVaultProtector<'_>,
        entropy: &mut impl EntropySource,
    ) -> Result<AccountInitializationOutcome, AccountInitializationError> {
        if self.store().local_identity()?.is_some() {
            return Err(StoreError::IdentityInitConflict.into());
        }
        let _backup_operation = self
            .account_backup_operations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mnemonic = AccountMnemonic::generate(entropy)?;
        let account_id = mnemonic.derive_root_signing_key()?.account_id();
        self.store().account_backup().begin(account_id)?;
        self.initialize_account(
            mnemonic,
            protector,
            matches!(protector, InitialVaultProtector::WindowsUser),
            true,
            entropy,
        )
    }

    #[cfg(test)]
    fn import_account_with_entropy(
        &self,
        words: &str,
        protector: InitialVaultProtector<'_>,
        entropy: &mut impl EntropySource,
    ) -> Result<AccountInitializationOutcome, AccountInitializationError> {
        let mnemonic = AccountMnemonic::import(words)?;
        self.initialize_account(mnemonic, protector, false, false, entropy)
    }

    fn initialize_account(
        &self,
        mnemonic: AccountMnemonic,
        protector: InitialVaultProtector<'_>,
        reveal_backup: bool,
        backup_pending: bool,
        entropy: &mut impl EntropySource,
    ) -> Result<AccountInitializationOutcome, AccountInitializationError> {
        if self.store().local_identity()?.is_some() {
            return Err(StoreError::IdentityInitConflict.into());
        }
        let root = mnemonic.derive_root_signing_key()?;
        let account_id = root.account_id();
        let device = DeviceKeyBundle::generate(1, entropy)?;
        let endpoint_secret = IrohEndpointSecret::generate(entropy)?;
        let endpoint_id = endpoint_id(&endpoint_secret);
        let binding = device.sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: endpoint_id,
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new())
                .expect("an empty direct-address list is bounded"),
            relay_urls: RelayUrls::new(Vec::new()).expect("an empty relay list is bounded"),
        })?;
        let mut mailbox_inbox_id = [0_u8; MailboxInboxId::BYTE_LEN];
        entropy.fill(&mut mailbox_inbox_id)?;
        let authorization = root.authorize_device(
            &device,
            binding,
            MailboxInboxId::from_bytes(mailbox_inbox_id),
            GovernanceRefs::new(Vec::new()).expect("an empty governance frontier is bounded"),
            0,
        )?;
        let (root_vault, device_vault) = seal_vaults(
            &mnemonic,
            account_id,
            &device,
            &endpoint_secret,
            protector,
            entropy,
        )?;
        let backup_words = reveal_backup.then(|| mnemonic.expose_words());
        let identity = InitialIdentity::new(root_vault, device_vault, authorization)?;
        if backup_pending {
            self.store()
                .install_initial_identity_with_backup(&identity)?;
        } else {
            self.store().install_initial_identity(&identity)?;
        }
        let identity = self
            .store()
            .local_identity()?
            .ok_or(AccountInitializationError::IdentityMarkerMissing)?;
        if identity.account_id() != account_id
            || identity.device_id() != device.device_id()
            || identity.device_generation() != device.generation()
            || identity.iroh_endpoint_id() != endpoint_id
        {
            return Err(AccountInitializationError::IdentityMarkerMismatch);
        }
        let account = InitializedAccount {
            identity,
            backup_words,
        };
        Ok(match self.activate_account(account_id) {
            Ok(()) => AccountInitializationOutcome::Ready(account),
            Err(error) => AccountInitializationOutcome::RecoveryRequired { account, error },
        })
    }

    fn activate_account(&self, account_id: AccountId) -> Result<(), LocalAccountActivationError> {
        let identity = self
            .store()
            .local_identity()?
            .ok_or(LocalAccountActivationError::IdentityUnavailable)?;
        if identity.account_id() != account_id {
            return Err(LocalAccountActivationError::IdentityMismatch);
        }
        self.recover_local_account_core_document(identity)?;
        self.recover_pending_relationship_publications_for_activation(account_id)?;
        run_after_relationship_publication_preflight_hook(self, account_id);
        self.ensure_no_pending_relationship_publications_for_activation(account_id)?;
        self.rebuild_account_view(account_id)?;
        self.ensure_no_pending_relationship_publications_for_activation(account_id)?;
        self.rebuild_account(account_id, &[], &ExternalContactEvidenceCatalog::empty())?;
        self.ensure_no_pending_relationship_publications_for_activation(account_id)?;
        self.clear_pending_relationship_publication_error(account_id)
            .map_err(|_| crate::RelationshipPublicationActivationRecoveryError::OwnerUnavailable)?;
        Ok(())
    }
}

#[cfg(test)]
type AfterRelationshipPublicationPreflightHook = Box<dyn FnOnce(&HubApp) + Send + 'static>;

#[cfg(test)]
static AFTER_RELATIONSHIP_PUBLICATION_PREFLIGHT_HOOK: std::sync::OnceLock<
    std::sync::Mutex<Option<(AccountId, AfterRelationshipPublicationPreflightHook)>>,
> = std::sync::OnceLock::new();

#[cfg(test)]
pub(crate) fn set_after_relationship_publication_preflight_hook(
    account_id: AccountId,
    hook: AfterRelationshipPublicationPreflightHook,
) {
    *AFTER_RELATIONSHIP_PUBLICATION_PREFLIGHT_HOOK
        .get_or_init(|| std::sync::Mutex::new(None))
        .lock()
        .expect("account activation test hook lock") = Some((account_id, hook));
}

#[cfg(test)]
fn run_after_relationship_publication_preflight_hook(app: &HubApp, account_id: AccountId) {
    let hook = {
        let mut slot = AFTER_RELATIONSHIP_PUBLICATION_PREFLIGHT_HOOK
            .get_or_init(|| std::sync::Mutex::new(None))
            .lock()
            .expect("account activation test hook lock");
        if slot
            .as_ref()
            .is_some_and(|(target_account, _)| *target_account == account_id)
        {
            slot.take().map(|(_, hook)| hook)
        } else {
            None
        }
    };
    if let Some(hook) = hook {
        hook(app);
    }
}

#[cfg(not(test))]
fn run_after_relationship_publication_preflight_hook(_app: &HubApp, _account_id: AccountId) {}

fn endpoint_id(secret: &IrohEndpointSecret) -> IrohEndpointId {
    let bytes = secret.to_bytes();
    let secret = hub_net::IrohSecretKey::from_bytes(&bytes);
    IrohEndpointId::from_bytes(*secret.public().as_bytes())
}

fn seal_vaults(
    mnemonic: &AccountMnemonic,
    account_id: AccountId,
    device: &DeviceKeyBundle,
    endpoint_secret: &IrohEndpointSecret,
    protector: InitialVaultProtector<'_>,
    entropy: &mut impl EntropySource,
) -> Result<(VaultRecord, VaultRecord), VaultError> {
    match protector {
        InitialVaultProtector::WindowsUser => Ok((
            VaultRecord::seal_root_windows(mnemonic, entropy)?,
            VaultRecord::seal_device_windows(account_id, device, endpoint_secret, entropy)?,
        )),
        InitialVaultProtector::Password(password) => Ok((
            VaultRecord::seal_root_password(mnemonic, password, entropy)?,
            VaultRecord::seal_device_password(
                account_id,
                device,
                endpoint_secret,
                password,
                entropy,
            )?,
        )),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AccountInitializationError {
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error(transparent)]
    Vault(#[from] VaultError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("durable initial identity marker is missing")]
    IdentityMarkerMissing,
    #[error("durable initial identity marker does not match generated device material")]
    IdentityMarkerMismatch,
}

#[derive(Debug, thiserror::Error)]
pub enum LocalAccountActivationError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("local identity is unavailable during account activation")]
    IdentityUnavailable,
    #[error("local identity does not match the account being activated")]
    IdentityMismatch,
    #[error("local account-core recovery failed")]
    Recovery(#[source] Box<AccountCoreRecoveryError>),
    #[error("initial account-view publication failed")]
    View(#[source] Box<RebuildAccountViewError>),
    #[error("pending relationship publication recovery failed")]
    RelationshipPublicationRecovery(
        #[source] Box<crate::RelationshipPublicationActivationRecoveryError>,
    ),
    #[error("initial account runtime rebuild failed")]
    Runtime(#[source] Box<HubAccountRebuildError>),
}

impl From<AccountCoreRecoveryError> for LocalAccountActivationError {
    fn from(error: AccountCoreRecoveryError) -> Self {
        Self::Recovery(Box::new(error))
    }
}

impl From<RebuildAccountViewError> for LocalAccountActivationError {
    fn from(error: RebuildAccountViewError) -> Self {
        Self::View(Box::new(error))
    }
}

impl From<crate::RelationshipPublicationActivationRecoveryError> for LocalAccountActivationError {
    fn from(error: crate::RelationshipPublicationActivationRecoveryError) -> Self {
        Self::RelationshipPublicationRecovery(Box::new(error))
    }
}

impl From<HubAccountRebuildError> for LocalAccountActivationError {
    fn from(error: HubAccountRebuildError) -> Self {
        Self::Runtime(Box::new(error))
    }
}

#[cfg(test)]
mod tests;
