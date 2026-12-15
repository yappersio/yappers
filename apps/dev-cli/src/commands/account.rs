use std::io::{self, IsTerminal, Read};

use clap::Subcommand;
use hub_app::{
    AccountInitializationOutcome, AccountRestoreOutcome, AccountRestorePhase, AccountRestoreReason,
    AccountRestoreStatus, HubApp, InitializedAccount, LocalAccountActivationError,
};
use hub_crypto::{VaultProtectorKind, VaultRecordKind};
use hub_store::{LocalIdentity, StoreError, VaultKey};
use zeroize::Zeroizing;

use super::{OutputMode, encode_id, write_json};

const MAX_MNEMONIC_INPUT_BYTES: u64 = 4 * 1024;

#[derive(Debug, Subcommand)]
pub enum AccountCommand {
    /// Create a new account protected by the current operating-system user.
    Create,
    /// Import a 12- or 24-word mnemonic from hidden TTY input or bounded stdin.
    Import,
    /// Activate and inspect the durable local account.
    Status,
    /// Archive an unreadable legacy restore anchor and retry without its unknown floor.
    IgnoreDamagedRestoreAnchor,
}

pub async fn run(command: AccountCommand, output: OutputMode) -> Result<(), AccountCommandError> {
    match command {
        AccountCommand::Create => create(output).await,
        AccountCommand::Import => import(output).await,
        AccountCommand::Status => status(output),
        AccountCommand::IgnoreDamagedRestoreAnchor => {
            let app = HubApp::open(None)?;
            let archived = app.ignore_damaged_restore_backup_anchor()?;
            if output.is_json() {
                write_json(&serde_json::json!({ "archived_anchor": archived }))?;
            } else if let Some(path) = archived {
                println!("archived_anchor={}", path.display());
            } else {
                println!("archived_anchor=none");
            }
            Ok(())
        }
    }
}

async fn create(output: OutputMode) -> Result<(), AccountCommandError> {
    if output.is_json() {
        return Err(AccountCommandError::JsonCreateUnsupported);
    }
    let app = HubApp::open(None)?;
    let outcome = app.create_account_platform_user(None).await?;
    emit_initialization(&app, outcome, output, true)
}

async fn import(output: OutputMode) -> Result<(), AccountCommandError> {
    let words = read_mnemonic()?;
    let app = HubApp::open(None)?;
    let outcome = app.import_account_platform_user(words.trim(), None).await?;
    match outcome {
        AccountRestoreOutcome::Pending(status) => emit_restore_status(&status, false, output),
        AccountRestoreOutcome::Ready(account) => emit_account(&app, &account, true, output, false),
        AccountRestoreOutcome::RecoveryRequired { account, error } => {
            emit_account(&app, &account, false, output, false)?;
            Err(AccountCommandError::Activation(error))
        }
    }
}

fn status(output: OutputMode) -> Result<(), AccountCommandError> {
    let app = HubApp::open(None)?;
    if let Some(restore) = app.account_restore_status()?
        && restore.phase != AccountRestorePhase::Ready
    {
        return emit_restore_status(&restore, app.store().local_identity()?.is_some(), output);
    }
    let Some(identity) = app.activate_local_account()? else {
        if output.is_json() {
            write_json(&serde_json::json!({ "account_initialized": false }))?;
        } else {
            println!("account_initialized=false");
        }
        return Ok(());
    };
    emit_identity(&app, identity, true, output, None)
}

fn restore_status_json(status: &AccountRestoreStatus, initialized: bool) -> serde_json::Value {
    let phase = match status.phase {
        AccountRestorePhase::Pending => "pending",
        AccountRestorePhase::FetchingHistory => "fetching_history",
        AccountRestorePhase::AuthorizingDevice => "authorizing_device",
        AccountRestorePhase::Activating => "activating",
        AccountRestorePhase::Ready => "ready",
        AccountRestorePhase::Incomplete => "incomplete",
    };
    let reason = status.reason.map(|reason| match reason {
        AccountRestoreReason::MailboxUnavailable => "mailbox_unavailable",
        AccountRestoreReason::HistoryNotFound => "history_not_found",
        AccountRestoreReason::Unsupported => "unsupported",
        AccountRestoreReason::InvalidHistory => "invalid_history",
        AccountRestoreReason::DiscoveryUnavailable => "discovery_unavailable",
        AccountRestoreReason::ActivationFailed => "activation_failed",
        AccountRestoreReason::DeviceLimit => "device_limit",
    });
    serde_json::json!({
        "account_initialized":initialized,"account_ready":false,"restore_phase":phase,"restore_reason":reason,
        "account_id":encode_id(status.account_id.as_bytes()),"device_id":encode_id(status.device_id.as_bytes()),
        "device_generation":status.device_generation,"iroh_endpoint_id":encode_id(status.endpoint_id.as_bytes()),
        "restore_attempt_generation":status.attempt_generation,"restore_retry_at_ms":status.retry_at_ms,
        // This command owns no retry runtime and exits after reporting durable state.
        "restore_retrying":false,
    })
}

fn emit_restore_status(
    status: &AccountRestoreStatus,
    initialized: bool,
    output: OutputMode,
) -> Result<(), AccountCommandError> {
    let value = restore_status_json(status, initialized);
    if output.is_json() {
        write_json(&value)?;
    } else {
        for (key, value) in value.as_object().expect("restore status object") {
            println!(
                "{key}={}",
                value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string())
            );
        }
    }
    Ok(())
}

fn emit_initialization(
    app: &HubApp,
    outcome: AccountInitializationOutcome,
    output: OutputMode,
    show_backup: bool,
) -> Result<(), AccountCommandError> {
    match outcome {
        AccountInitializationOutcome::Ready(account) => {
            emit_account(app, &account, true, output, show_backup)?;
            Ok(())
        }
        AccountInitializationOutcome::RecoveryRequired { account, error } => {
            emit_account(app, &account, false, output, show_backup)?;
            Err(AccountCommandError::Activation(error))
        }
    }
}

fn emit_account(
    app: &HubApp,
    account: &InitializedAccount,
    ready: bool,
    output: OutputMode,
    show_backup: bool,
) -> Result<(), AccountCommandError> {
    let backup = show_backup.then(|| account.backup_words()).flatten();
    emit_identity(app, account.identity(), ready, output, backup)
}

fn emit_identity(
    app: &HubApp,
    identity: LocalIdentity,
    ready: bool,
    output: OutputMode,
    backup_words: Option<&str>,
) -> Result<(), AccountCommandError> {
    let root_protector = match app
        .store()
        .vault()
        .load(VaultKey::new(identity.account_id(), VaultRecordKind::Root))
    {
        Ok(snapshot) => Some(protector_name(snapshot.protector_kind())),
        Err(StoreError::VaultNotFound) => None,
        Err(error) => return Err(error.into()),
    };
    let device_protector = protector_name(
        app.store()
            .vault()
            .load(VaultKey::new(
                identity.account_id(),
                VaultRecordKind::Device,
            ))?
            .protector_kind(),
    );
    if output.is_json() {
        write_json(&serde_json::json!({
            "account_initialized": true,
            "account_ready": ready,
            "account_id": encode_id(identity.account_id().as_bytes()),
            "device_id": encode_id(identity.device_id().as_bytes()),
            "device_generation": identity.device_generation(),
            "iroh_endpoint_id": encode_id(identity.iroh_endpoint_id().as_bytes()),
            "manifest_id": encode_id(identity.manifest_id().as_bytes()),
            "account_admin": root_protector.is_some(),
            "root_protector": root_protector,
            "device_protector": device_protector,
        }))?;
        return Ok(());
    }
    println!("account_initialized=true");
    println!("account_ready={ready}");
    println!("account_id={}", encode_id(identity.account_id().as_bytes()));
    println!("device_id={}", encode_id(identity.device_id().as_bytes()));
    println!("device_generation={}", identity.device_generation());
    println!(
        "iroh_endpoint_id={}",
        encode_id(identity.iroh_endpoint_id().as_bytes())
    );
    println!(
        "manifest_id={}",
        encode_id(identity.manifest_id().as_bytes())
    );
    println!("account_admin={}", root_protector.is_some());
    println!("root_protector={}", root_protector.unwrap_or("none"));
    println!("device_protector={device_protector}");
    if let Some(words) = backup_words {
        println!("backup_words={words}");
        println!("backup_words_shown=true");
    }
    Ok(())
}

fn read_mnemonic() -> Result<Zeroizing<String>, AccountCommandError> {
    let stdin = io::stdin();
    let input = if stdin.is_terminal() {
        Zeroizing::new(rpassword::prompt_password("Recovery phrase: ")?)
    } else {
        let mut input = Zeroizing::new(String::new());
        stdin
            .lock()
            .take(MAX_MNEMONIC_INPUT_BYTES + 1)
            .read_to_string(&mut input)?;
        input
    };
    if input.len() as u64 > MAX_MNEMONIC_INPUT_BYTES {
        return Err(AccountCommandError::MnemonicTooLarge);
    }
    if input.trim().is_empty() {
        return Err(AccountCommandError::MnemonicMissing);
    }
    Ok(input)
}

const fn protector_name(kind: VaultProtectorKind) -> &'static str {
    match kind {
        VaultProtectorKind::PasswordArgon2id => "password_argon2id",
        VaultProtectorKind::WindowsUserDpapi => "windows_user_dpapi",
        VaultProtectorKind::LinuxSecretService => "linux_secret_service",
        VaultProtectorKind::MacOsUserKeychain => "macos_user_keychain",
        VaultProtectorKind::AndroidKeystore => "android_keystore",
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AccountCommandError {
    #[error("account create does not support --json because backup words must be shown once")]
    JsonCreateUnsupported,
    #[error("mnemonic input is empty")]
    MnemonicMissing,
    #[error("mnemonic input exceeds 4096 bytes")]
    MnemonicTooLarge,
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Initialization(#[from] hub_app::AccountInitializationError),
    #[error(transparent)]
    Activation(#[from] LocalAccountActivationError),
    #[error(transparent)]
    RestoreAnchor(#[from] hub_app::AccountBackupImportError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::ids::{AccountId, DeviceId, IrohEndpointId};

    #[test]
    fn pending_restore_output_never_claims_ready_or_a_retry_owner_or_exposes_credentials() {
        let status = AccountRestoreStatus {
            account_id: AccountId::from_bytes([1; 32]),
            device_id: DeviceId::from_bytes([2; 32]),
            device_generation: 1,
            endpoint_id: IrohEndpointId::from_bytes([3; 32]),
            attempt_generation: 7,
            phase: AccountRestorePhase::Incomplete,
            reason: Some(AccountRestoreReason::MailboxUnavailable),
            retry_at_ms: Some(5000),
            retrying: true,
        };
        let pending = restore_status_json(&status, false);
        assert_eq!(pending["account_initialized"], false);
        assert_eq!(pending["account_ready"], false);
        assert_eq!(pending["restore_retrying"], false);
        assert_eq!(pending["restore_phase"], "incomplete");
        assert_eq!(pending["restore_reason"], "mailbox_unavailable");
        assert_eq!(pending["restore_attempt_generation"], 7);
        assert_eq!(pending["restore_retry_at_ms"], 5000);
        assert_eq!(
            pending["account_id"],
            encode_id(status.account_id.as_bytes())
        );
        assert!(pending.get("backup_words").is_none());
        assert!(pending.get("vault").is_none());
        assert!(pending.get("nonce").is_none());
        // Installation may precede resolver publication; status still cannot announce Ready.
        let mut activating = status;
        activating.phase = AccountRestorePhase::Activating;
        let installed = restore_status_json(&activating, true);
        assert_eq!(installed["account_initialized"], true);
        assert_eq!(installed["account_ready"], false);
        assert_eq!(installed["restore_retrying"], false);
        assert_eq!(installed["restore_phase"], "activating");
    }
}
