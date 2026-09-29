use std::io::{self, IsTerminal, Read};

use clap::Subcommand;
use hub_app::{
    AccountInitializationOutcome, HubApp, InitializedAccount, LocalAccountActivationError,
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
}

pub async fn run(command: AccountCommand, output: OutputMode) -> Result<(), AccountCommandError> {
    match command {
        AccountCommand::Create => create(output).await,
        AccountCommand::Import => import(output).await,
        AccountCommand::Status => status(output),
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
    emit_initialization(&app, outcome, output, false)
}

fn status(output: OutputMode) -> Result<(), AccountCommandError> {
    let app = HubApp::open(None)?;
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
    Store(#[from] StoreError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}
