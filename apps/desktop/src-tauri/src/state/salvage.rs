//! The durable "Recover data" job, its journal and the Settings > Storage list.
//!
//! Scanning and importing run off the UI thread and never on startup. The journal is the only
//! state: a crash leaves it as it was, and the next import resumes the categories that did not
//! finish. The old folder is never written by the job; deletion is a separate command that
//! destroys the old keys first and removes entries by literal path without following links.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use hub_app::is_moved_aside_name;
use hub_core::{ids::AccountId, sync::LockExt};
use hub_store::salvage::{SalvageCategory, SalvageKeys, SalvageReader, SalvageReport};
use serde::{Deserialize, Serialize};
#[cfg(feature = "gui")]
use tauri::AppHandle;
use zeroize::Zeroizing;

use super::{
    DesktopState, StartupAccount,
    settings_file::{read_settings_file, write_settings_file},
};

const JOURNAL_FILE: &str = "salvage.json";
const SOURCE_FILE: &str = "salvage-source.json";
const WORK_DIR: &str = "salvage-work";
const MAX_OLD_DATA_ENTRIES: usize = 256;

/// Test/process-wide cancellation: the running import reads it between rows and categories.
static SALVAGE_CANCEL: AtomicBool = AtomicBool::new(false);
static SALVAGE_RUNNING: AtomicBool = AtomicBool::new(false);

/// Claims the one salvage job slot; false while an import or a deletion holds it.
fn claim_job_slot() -> bool {
    SALVAGE_RUNNING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

fn release_job_slot() {
    SALVAGE_RUNNING.store(false, Ordering::Release);
}

/// Whether an import, a scan or a deletion holds the one salvage job slot.
pub(crate) fn salvage_running() -> bool {
    SALVAGE_RUNNING.load(Ordering::Acquire)
}

/// Releases the one job slot however the work that claimed it ends.
struct JobSlot;

impl Drop for JobSlot {
    fn drop(&mut self) {
        release_job_slot();
    }
}

fn claim_job_slot_guard() -> Option<JobSlot> {
    claim_job_slot().then_some(JobSlot)
}

/// What the job is doing, as the recovery screen shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SalvageState {
    Available,
    Scanned,
    Importing,
    Completed,
    Skipped,
    Cancelled,
    Failed,
}

impl SalvageState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Scanned => "scanned",
            Self::Importing => "importing",
            Self::Completed => "completed",
            Self::Skipped => "skipped",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }
}

/// One category's stable result, independent of the note code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SalvageOutcome {
    Imported,
    Noted,
    Skipped,
    Failed,
    NotFound,
    AnotherVersion,
    Unreadable,
}

/// Why a category finished without importing: a stable code the UI words itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SalvageNoteCode {
    AccountAlreadyRestored,
    DatabaseUnreadable,
    FileIndexUnreadable,
    FileStoreMissing,
    ReissuedAfterDeviceChange,
}

/// One category's imported result.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SalvageCategoryDone {
    /// What the category did; `note_code` says why when this is `noted`.
    pub outcome: SalvageOutcome,
    pub read: u64,
    pub damaged: u64,
    pub skipped: u64,
    pub bytes: u64,
    /// Why a `noted` category imported nothing; absent on a plain import.
    pub note_code: Option<SalvageNoteCode>,
}

impl SalvageCategoryDone {
    /// A category that imported its data.
    fn imported() -> Self {
        Self {
            outcome: SalvageOutcome::Imported,
            read: 0,
            damaged: 0,
            skipped: 0,
            bytes: 0,
            note_code: None,
        }
    }

    /// A category that finished without importing and says why, as a code the UI words.
    fn noted(note_code: SalvageNoteCode) -> Self {
        Self {
            outcome: SalvageOutcome::Noted,
            note_code: Some(note_code),
            ..Self::imported()
        }
    }

    /// A category that ended without importing anything.
    fn skipped() -> Self {
        Self {
            outcome: SalvageOutcome::Skipped,
            ..Self::imported()
        }
    }
}

/// The journal, stored in the new data folder.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SalvageJournal {
    pub source: String,
    pub state: SalvageState,
    pub selected: Vec<String>,
    pub completed: BTreeMap<String, SalvageCategoryDone>,
    /// Categories whose last attempt ended with an error; a retry imports them again.
    pub failed: BTreeSet<String>,
    /// This job created the account from the old root keys, so the account body may restore into
    /// it. An account that already had state merges instead.
    pub created_account: bool,
    pub report: Option<SalvageReport>,
    pub account_id: Option<String>,
    pub old_device_id: Option<String>,
    pub old_device_generation: Option<u32>,
    pub root_readable: bool,
    pub root_needs_password: bool,
    pub device_readable: bool,
    pub error: Option<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

/// The status DTO for the recovery screen.
#[derive(Clone, Debug, Serialize)]
pub struct SalvageStatusDto {
    pub state: String,
    pub source: Option<String>,
    pub account_id: Option<String>,
    pub old_device_id: Option<String>,
    pub old_device_generation: Option<u32>,
    pub root_readable: bool,
    pub root_needs_password: bool,
    pub device_readable: bool,
    pub categories: Vec<SalvageCategoryDto>,
    pub error: Option<String>,
    /// When a completed recovery should remind the person that the old folder still exists.
    pub reminder_at_ms: Option<u64>,
    pub updated_at_ms: u64,
}

/// One row of the recovery table.
#[derive(Clone, Debug, Serialize)]
pub struct SalvageCategoryDto {
    pub key: String,
    pub label: String,
    pub read: u64,
    pub damaged: u64,
    pub skipped: u64,
    pub bytes: u64,
    pub done: bool,
    pub available: bool,
    pub another_version: bool,
    pub unreadable: bool,
    pub not_found: bool,
    /// What this category actually did; serialised as its snake_case name.
    pub outcome: SalvageOutcome,
    /// Why a `noted` category imported nothing; the UI words this code itself.
    pub note_code: Option<SalvageNoteCode>,
}

/// One moved-aside folder in Settings > Storage.
#[derive(Clone, Debug, Serialize)]
pub struct OldDataDto {
    pub path: String,
    pub name: String,
    pub bytes: u64,
    pub modified_ms: Option<u64>,
    pub has_database: bool,
    pub has_vault: bool,
}

/// A refused salvage host command: `{ code }`, like every command error.
#[derive(Debug, Serialize)]
pub struct SalvageCommandError {
    code: &'static str,
}

impl SalvageCommandError {
    pub(crate) const fn new(code: &'static str) -> Self {
        Self { code }
    }

    /// The swarm's headless commands answer with this code.
    #[cfg(feature = "swarm-hooks")]
    pub(crate) const fn code(&self) -> &'static str {
        self.code
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn data_dir(state: &DesktopState) -> PathBuf {
    state.app.store().data_dir().to_path_buf()
}

/// The journal, or the source the move left behind, for a directory read
/// without an open account (the startup error screen).
pub(crate) fn salvage_status_in(directory: &Path) -> SalvageStatusDto {
    // A crash left the journal importing with no job alive: report it failed, so the screen
    // offers the categories that did not finish.
    if !SALVAGE_RUNNING.load(Ordering::Acquire) {
        fail_interrupted_journal(directory);
    }
    match load_journal(directory) {
        Some(journal) => status_from_journal(&journal),
        None => status_from_source(resolve_source(directory)),
    }
}

/// The request file the move writes into the fresh folder.
#[derive(Serialize, Deserialize)]
struct SourceRequest {
    source: String,
}

/// Whether `candidate` is a moved-aside sibling of `data_dir`: the same rule deletion uses, so a
/// request can never point the job at another folder or another tree.
fn is_moved_aside_sibling(data_dir: &Path, candidate: &Path) -> bool {
    let (Some(parent), Some(name)) = (candidate.parent(), candidate.file_name()) else {
        return false;
    };
    let (Some(data_parent), Some(data_name)) = (data_dir.parent(), data_dir.file_name()) else {
        return false;
    };
    parent == data_parent && is_moved_aside_name(data_name, name)
}

fn read_source_request(data_dir: &Path) -> Option<PathBuf> {
    let request: SourceRequest = read_settings_file(&data_dir.join(SOURCE_FILE))
        .ok()
        .flatten()?;
    let source = PathBuf::from(request.source);
    (source.is_dir() && is_moved_aside_sibling(data_dir, &source)).then_some(source)
}

fn write_source_request(data_dir: &Path, source: &Path) -> std::io::Result<()> {
    fs::create_dir_all(data_dir)?;
    write_settings_file(
        &data_dir.join(SOURCE_FILE),
        &SourceRequest {
            source: source.to_string_lossy().into_owned(),
        },
    )
}

/// The newest moved-aside sibling that still holds a vault or a database.
fn newest_moved_aside(data_dir: &Path) -> Option<PathBuf> {
    let parent = data_dir.parent()?;
    let name = data_dir.file_name()?;
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for entry in fs::read_dir(parent)
        .ok()?
        .flatten()
        .take(MAX_OLD_DATA_ENTRIES)
    {
        if !is_moved_aside_name(name, &entry.file_name()) {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.is_dir() {
            continue;
        }
        if !path.join("hub.redb").is_file() && !path.join("vault").is_dir() {
            continue;
        }
        let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
        if best.as_ref().is_none_or(|(time, _)| modified > *time) {
            best = Some((modified, path));
        }
    }
    best.map(|(_, path)| path)
}

fn resolve_source(data_dir: &Path) -> Option<PathBuf> {
    read_source_request(data_dir).or_else(|| newest_moved_aside(data_dir))
}

fn journal_path(data_dir: &Path) -> PathBuf {
    data_dir.join(JOURNAL_FILE)
}

fn load_journal(data_dir: &Path) -> Option<SalvageJournal> {
    read_settings_file(&journal_path(data_dir)).ok().flatten()
}

fn save_journal(data_dir: &Path, journal: &SalvageJournal) -> std::io::Result<()> {
    write_settings_file(&journal_path(data_dir), journal)
}

fn category_label(category: SalvageCategory) -> &'static str {
    match category {
        SalvageCategory::Keys => "Account and device keys",
        SalvageCategory::Identity => "Identity",
        SalvageCategory::Profile => "Profile",
        SalvageCategory::Friends => "Friends",
        SalvageCategory::Blocks => "Blocked and ignored people",
        SalvageCategory::Spaces => "Spaces",
        SalvageCategory::DmHistory => "DM history",
        SalvageCategory::Mailbox => "Mailbox tickets",
        SalvageCategory::BackupBuddies => "Backup buddies",
        SalvageCategory::HeldCopies => "Backups you keep for friends",
        SalvageCategory::Settings => "Settings",
        SalvageCategory::SentFiles => "Files you sent",
    }
}

/// Whether importing this category needs the old account identity to prove the rows are ours.
fn category_needs_account(category: SalvageCategory) -> bool {
    matches!(
        category,
        SalvageCategory::Profile
            | SalvageCategory::Friends
            | SalvageCategory::Blocks
            | SalvageCategory::Spaces
            | SalvageCategory::DmHistory
            | SalvageCategory::BackupBuddies
            | SalvageCategory::HeldCopies
            | SalvageCategory::SentFiles
    )
}

fn category_dto(category: SalvageCategory, journal: &SalvageJournal) -> SalvageCategoryDto {
    let report = journal
        .report
        .as_ref()
        .and_then(|report| report.categories.get(&category));
    let done = journal.completed.get(category.as_str());
    let independent = matches!(
        category,
        SalvageCategory::Keys | SalvageCategory::Identity | SalvageCategory::Settings
    );
    let another_version = !independent
        && (report.is_some_and(|report| report.another_version)
            || journal
                .report
                .as_ref()
                .is_some_and(|report| report.database.another_version));
    let outcome = match done {
        Some(done) => done.outcome,
        None if journal.failed.contains(category.as_str()) => SalvageOutcome::Failed,
        None if another_version => SalvageOutcome::AnotherVersion,
        None if report.is_some_and(|report| report.unreadable) => SalvageOutcome::Unreadable,
        None if report.is_some_and(|report| report.not_found && report.read == 0) => {
            SalvageOutcome::NotFound
        }
        None => SalvageOutcome::Skipped,
    };
    SalvageCategoryDto {
        key: category.as_str().to_owned(),
        label: category_label(category).to_owned(),
        read: report.map_or(0, |report| report.read),
        damaged: report.map_or(0, |report| report.damaged),
        skipped: done.map_or(0, |done| done.skipped),
        bytes: done.map_or(0, |done| done.bytes),
        done: done.is_some(),
        available: done.is_some()
            || report.is_some_and(|report| report.offered())
            || matches!(
                category,
                SalvageCategory::Keys
                    | SalvageCategory::Identity
                    | SalvageCategory::Settings
                    | SalvageCategory::SentFiles
            ),
        another_version,
        unreadable: report.is_some_and(|report| report.unreadable),
        not_found: report.is_some_and(|report| report.not_found),
        outcome,
        note_code: done.and_then(|done| done.note_code),
    }
}

fn status_from_journal(journal: &SalvageJournal) -> SalvageStatusDto {
    SalvageStatusDto {
        state: journal.state.as_str().to_owned(),
        source: Some(journal.source.clone()),
        account_id: journal.account_id.clone(),
        old_device_id: journal.old_device_id.clone(),
        old_device_generation: journal.old_device_generation,
        root_readable: journal.root_readable,
        root_needs_password: journal.root_needs_password,
        device_readable: journal.device_readable,
        categories: SalvageCategory::ALL
            .into_iter()
            .map(|category| category_dto(category, journal))
            .collect(),
        error: journal.error.clone(),
        reminder_at_ms: (journal.state == SalvageState::Completed).then(|| {
            journal
                .updated_at_ms
                .saturating_add(30 * 24 * 60 * 60 * 1000)
        }),
        updated_at_ms: journal.updated_at_ms,
    }
}

fn status_from_source(source: Option<PathBuf>) -> SalvageStatusDto {
    SalvageStatusDto {
        state: if source.is_some() {
            "available".to_owned()
        } else {
            "unavailable".to_owned()
        },
        source: source.map(|path| path.to_string_lossy().into_owned()),
        account_id: None,
        old_device_id: None,
        old_device_generation: None,
        root_readable: false,
        root_needs_password: false,
        device_readable: false,
        categories: SalvageCategory::ALL
            .into_iter()
            .map(|category| SalvageCategoryDto {
                key: category.as_str().to_owned(),
                label: category_label(category).to_owned(),
                read: 0,
                damaged: 0,
                skipped: 0,
                bytes: 0,
                done: false,
                available: true,
                another_version: false,
                unreadable: false,
                not_found: false,
                outcome: SalvageOutcome::Skipped,
                note_code: None,
            })
            .collect(),
        error: None,
        reminder_at_ms: None,
        updated_at_ms: now_ms(),
    }
}

/// Ends the journal in `state`, and removes the job's work copies: a completed, cancelled or
/// failed job no longer needs them, and a resume starts from the old folder again.
fn finish_job(directory: &Path, journal: &mut SalvageJournal, state: SalvageState) {
    journal.state = state;
    journal.updated_at_ms = now_ms();
    let _ = save_journal(directory, journal);
    cleanup_work(&directory.join(WORK_DIR));
}

/// A journal still marked importing with no live job becomes failed, keeping every completed
/// category so a retry resumes the rest.
fn fail_interrupted_journal(directory: &Path) {
    let Some(mut journal) = load_journal(directory) else {
        return;
    };
    if journal.state != SalvageState::Importing {
        return;
    }
    journal
        .error
        .get_or_insert_with(|| "salvage_import_failed".to_owned());
    finish_job(directory, &mut journal, SalvageState::Failed);
}

/// Restore writes the body into the empty account this job just carried the old keys into.
/// Every other run merges into the current state, so a newer account is never replaced.
fn adoption_restores(journal: &SalvageJournal) -> bool {
    journal.created_account
}

/// Whether importing this category recovers the account itself, which reissues the mailbox
/// tickets; the mailbox category then ends with its note even though the screen hides it.
const fn recovers_account(category: SalvageCategory) -> bool {
    matches!(
        category,
        SalvageCategory::Keys
            | SalvageCategory::Profile
            | SalvageCategory::Friends
            | SalvageCategory::Blocks
            | SalvageCategory::Spaces
            | SalvageCategory::BackupBuddies
            | SalvageCategory::HeldCopies
    )
}

/// Adds the mailbox note to a selection that recovers the account: the note is not a choice the
/// screen offers, and a completed recovery always reissues the old tickets for the new device.
fn with_mailbox_note(mut selected: Vec<String>, created_account: bool) -> Vec<String> {
    let mailbox = SalvageCategory::Mailbox.as_str();
    let recovers = created_account
        || selected
            .iter()
            .filter_map(|name| SalvageCategory::parse(name))
            .any(recovers_account);
    if recovers && !selected.iter().any(|name| name == mailbox) {
        selected.push(mailbox.to_owned());
    }
    selected
}

/// Claims the one job and writes the importing journal. The returned guard releases the slot when
/// the task that owns it ends, however it ends.
fn prepare_salvage_import(
    state: &DesktopState,
    categories: Vec<String>,
) -> Result<(SalvageStatusDto, JobSlot), SalvageCommandError> {
    let job = claim_job_slot_guard().ok_or_else(|| SalvageCommandError::new("salvage_busy"))?;
    SALVAGE_CANCEL.store(false, Ordering::Release);
    let directory = data_dir(state);
    let mut journal =
        load_journal(&directory).ok_or_else(|| SalvageCommandError::new("salvage_unavailable"))?;
    let mut selected = Vec::new();
    for name in categories {
        let Some(category) = SalvageCategory::parse(&name) else {
            return Err(SalvageCommandError::new("salvage_category_invalid"));
        };
        if !selected.contains(&category.as_str().to_owned()) {
            selected.push(category.as_str().to_owned());
        }
    }
    if selected.is_empty() {
        return Err(SalvageCommandError::new("salvage_category_invalid"));
    }
    let selected = with_mailbox_note(selected, journal.created_account);
    // Every import starts from the old folder; `SalvageReader::database_copy` repairs its own
    // copy, so a retry after a failed, cancelled or killed attempt never reads raw bytes.
    cleanup_work(&directory.join(WORK_DIR));
    for name in &selected {
        journal.failed.remove(name);
    }
    journal.selected = selected;
    journal.state = SalvageState::Importing;
    journal.error = None;
    journal.updated_at_ms = now_ms();
    save_journal(&directory, &journal)
        .map_err(|_| SalvageCommandError::new("salvage_import_failed"))?;
    Ok((status_from_journal(&journal), job))
}

/// Ends a journal left importing when the task did not finish. The job slot is released by the
/// guard `prepare_salvage_import` returns, which the task holds from start to end.
struct SalvageTask {
    state: std::sync::Arc<DesktopState>,
}

impl Drop for SalvageTask {
    fn drop(&mut self) {
        fail_interrupted_journal(&data_dir(&self.state));
    }
}

impl DesktopState {
    /// The current journal, or the source the move left behind.
    pub(crate) fn salvage_status(&self) -> SalvageStatusDto {
        salvage_status_in(&data_dir(self))
    }

    /// Scans the old folder and writes the first journal. Never called at startup. Claims the
    /// one job slot, so a scan cannot overlap an import or a deletion.
    pub(crate) fn salvage_scan(&self) -> Result<SalvageStatusDto, SalvageCommandError> {
        let _job =
            claim_job_slot_guard().ok_or_else(|| SalvageCommandError::new("salvage_busy"))?;
        let directory = data_dir(self);
        let source =
            resolve_source(&directory).ok_or(SalvageCommandError::new("salvage_source_missing"))?;
        // Section 7: the only delete in the old folder is cleartext staging left by an earlier
        // run. It never touches data, keys or settings.
        super::composer_attachments::sweep_staged_files(&source);
        // A scan starts a new job: no earlier run's copies may survive it.
        cleanup_work(&directory.join(WORK_DIR));
        let work = directory.join(WORK_DIR).join(work_name(&source));
        let scan = SalvageReader::new(&source, &work)
            .scan()
            .map_err(|_| SalvageCommandError::new("salvage_scan_failed"))?;
        let keys = SalvageKeys::read(&source)
            .map_err(|_| SalvageCommandError::new("salvage_keys_unreadable"))?;
        let now = now_ms();
        let journal = SalvageJournal {
            source: source.to_string_lossy().into_owned(),
            state: SalvageState::Scanned,
            selected: Vec::new(),
            completed: BTreeMap::new(),
            failed: BTreeSet::new(),
            created_account: false,
            report: Some(scan.report),
            account_id: keys.account_id().map(hex_account),
            old_device_id: keys.old_device().map(|(device, _)| hex_device(device)),
            old_device_generation: keys.old_device().map(|(_, generation)| generation),
            root_readable: keys.has_root(),
            root_needs_password: keys.root_needs_password(),
            device_readable: keys.has_device(),
            error: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        save_journal(&directory, &journal)
            .map_err(|_| SalvageCommandError::new("salvage_scan_failed"))?;
        Ok(status_from_journal(&journal))
    }

    /// Marks the job skipped for good; the request file and the old folder stay.
    pub(crate) fn salvage_skip(&self) -> Result<SalvageStatusDto, SalvageCommandError> {
        SALVAGE_CANCEL.store(true, Ordering::Release);
        let directory = data_dir(self);
        let mut journal =
            load_journal(&directory).ok_or(SalvageCommandError::new("salvage_unavailable"))?;
        journal.state = SalvageState::Skipped;
        journal.updated_at_ms = now_ms();
        save_journal(&directory, &journal)
            .map_err(|_| SalvageCommandError::new("salvage_skip_failed"))?;
        // A running import cancels and cleans up after itself; a skip with no job cleans now.
        if !SALVAGE_RUNNING.load(Ordering::Acquire) {
            cleanup_work(&directory.join(WORK_DIR));
        }
        Ok(status_from_journal(&journal))
    }

    #[cfg(feature = "gui")]
    /// Begins (or resumes) an import off the UI thread. Progress is in the journal.
    pub(crate) fn start_salvage_import(
        app: AppHandle,
        state: &std::sync::Arc<DesktopState>,
        runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
        categories: Vec<String>,
        password: Option<String>,
    ) -> Result<SalvageStatusDto, SalvageCommandError> {
        let password = password.map(Zeroizing::new);
        let (status, job) = prepare_salvage_import(state, categories)?;
        let directory = data_dir(state);
        let task_state = std::sync::Arc::clone(state);
        let task_runtime = std::sync::Arc::clone(runtime);
        runtime.spawn("salvage-import", async move {
            let _job = job;
            let _task = SalvageTask {
                state: std::sync::Arc::clone(&task_state),
            };
            let result = run_import(app.clone(), task_state, task_runtime, password).await;
            if let Err(error) = result
                && let Some(mut journal) = load_journal(&directory)
            {
                journal.error = Some(error.to_owned());
                let ended = if SALVAGE_CANCEL.load(Ordering::Acquire) {
                    SalvageState::Cancelled
                } else {
                    SalvageState::Failed
                };
                finish_job(&directory, &mut journal, ended);
            }
        });
        Ok(status)
    }

    /// Every moved-aside folder beside this data folder.
    pub(crate) fn list_old_data(&self) -> Vec<OldDataDto> {
        let directory = data_dir(self);
        let Some(parent) = directory.parent() else {
            return Vec::new();
        };
        let Some(name) = directory.file_name() else {
            return Vec::new();
        };
        let mut entries = Vec::new();
        let Ok(rows) = fs::read_dir(parent) else {
            return Vec::new();
        };
        for entry in rows.flatten().take(MAX_OLD_DATA_ENTRIES) {
            if !is_moved_aside_name(name, &entry.file_name()) {
                continue;
            }
            let path = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !metadata.is_dir() {
                continue;
            }
            entries.push(OldDataDto {
                path: path.to_string_lossy().into_owned(),
                name: entry.file_name().to_string_lossy().into_owned(),
                bytes: directory_bytes(&path),
                modified_ms: metadata
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                    .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)),
                has_database: path.join("hub.redb").is_file(),
                has_vault: path.join("vault").is_dir(),
            });
        }
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.modified_ms));
        entries
    }

    /// Deletes one moved-aside folder after destroying its keys. Never follows a link. A running
    /// job refuses the deletion with `salvage_busy`; the two never share the folder.
    pub(crate) async fn delete_old_data(&self, path: &str) -> Result<(), SalvageCommandError> {
        let _job =
            claim_job_slot_guard().ok_or_else(|| SalvageCommandError::new("salvage_busy"))?;
        let directory = data_dir(self);
        let candidate = PathBuf::from(path);
        tokio::task::spawn_blocking(move || delete_old_data_now(&directory, &candidate))
            .await
            .map_err(|_| SalvageCommandError::new("salvage_delete_failed"))?
    }
}

/// The swarm's headless import: the same journal and runner as the host command, without an
/// `AppHandle` to spawn through. Only the `swarm-hooks` build compiles it.
#[cfg(feature = "swarm-hooks")]
impl DesktopState {
    pub(crate) fn start_salvage_import_headless(
        self: &std::sync::Arc<Self>,
        categories: Vec<String>,
        password: Option<String>,
    ) -> Result<SalvageStatusDto, SalvageCommandError> {
        let password = password.map(Zeroizing::new);
        let (status, job) = prepare_salvage_import(self, categories)?;
        let state = std::sync::Arc::clone(self);
        tokio::spawn(async move {
            let _job = job;
            let directory = data_dir(&state);
            let mut start_network =
                || crate::swarm_hooks::spawn_network_start(std::sync::Arc::clone(&state));
            if let Err(error) = run_import_state(&state, password, &mut start_network).await
                && let Some(mut journal) = load_journal(&directory)
            {
                journal.error = Some(error.to_owned());
                let ended = if SALVAGE_CANCEL.load(Ordering::Acquire) {
                    SalvageState::Cancelled
                } else {
                    SalvageState::Failed
                };
                finish_job(&directory, &mut journal, ended);
            }
        });
        Ok(status)
    }
}

fn delete_old_data_now(directory: &Path, candidate: &Path) -> Result<(), SalvageCommandError> {
    if !is_moved_aside_sibling(directory, candidate) {
        return Err(SalvageCommandError::new("salvage_path_refused"));
    }
    let metadata = fs::symlink_metadata(candidate)
        .map_err(|_| SalvageCommandError::new("salvage_delete_failed"))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(SalvageCommandError::new("salvage_path_refused"));
    }
    destroy_keys_literal(candidate)
        .map_err(|_| SalvageCommandError::new("salvage_delete_failed"))?;
    delete_tree_no_links(candidate)
        .map_err(|_| SalvageCommandError::new("salvage_delete_failed"))?;
    let journal = load_journal(directory);
    if journal
        .as_ref()
        .is_some_and(|journal| Path::new(&journal.source) == candidate)
    {
        let _ = fs::remove_file(journal_path(directory));
        let _ = fs::remove_dir_all(directory.join(WORK_DIR).join(work_name(candidate)));
    }
    if read_source_request(directory).is_some_and(|source| source == candidate) {
        let _ = fs::remove_file(directory.join(SOURCE_FILE));
    }
    Ok(())
}

#[cfg(feature = "gui")]
async fn run_import(
    app: AppHandle,
    state: std::sync::Arc<DesktopState>,
    runtime: std::sync::Arc<crate::account_host::AccountRuntime>,
    password: Option<Zeroizing<String>>,
) -> Result<(), &'static str> {
    let task_app = app.clone();
    let mut start_network = move || crate::spawn_network_start(task_app.clone(), &runtime);
    run_import_state(&state, password, &mut start_network).await
}

async fn run_import_state(
    state: &DesktopState,
    password: Option<Zeroizing<String>>,
    start_network: &mut (dyn FnMut() + Send),
) -> Result<(), &'static str> {
    let directory = data_dir(state);
    let mut journal = load_journal(&directory).ok_or("salvage_unavailable")?;
    let source = PathBuf::from(&journal.source);
    let work = directory.join(WORK_DIR).join(work_name(&source));
    // A whole-file loss leaves keys and settings importable; the database categories say so.
    let database = SalvageReader::new(&source, &work).database_copy().ok();
    let keys = SalvageKeys::read(&source).map_err(|_| "salvage_keys_unreadable")?;
    if let Some(local) = state
        .app
        .store()
        .local_identity()
        .map_err(|_| "salvage_store_unreadable")?
        && keys
            .account_id()
            .is_some_and(|old| old != local.account_id())
    {
        journal.state = SalvageState::Failed;
        journal.error = Some("This data belongs to a different account".to_owned());
        journal.updated_at_ms = now_ms();
        let _ = save_journal(&directory, &journal);
        return Err("salvage_wrong_account");
    }
    let password_text = password.as_ref().map(|password| password.as_str());
    let selected = journal.selected.clone();
    let old_account = keys.account_id();
    let mut account_outcome: Option<SalvageCategoryDone> = None;
    let mut account_failure: Option<&'static str> = None;
    let mut first_error: Option<&'static str> = None;

    for name in selected {
        if SALVAGE_CANCEL.load(Ordering::Acquire) {
            finish_job(&directory, &mut journal, SalvageState::Cancelled);
            return Ok(());
        }
        if journal.completed.contains_key(&name) {
            continue;
        }
        let category = SalvageCategory::parse(&name).ok_or("salvage_category_invalid")?;
        // An unreadable old account cannot prove the rows are this account's: every category
        // that needs the account is refused, while keys and settings still go.
        let mut created_account = false;
        let outcome = if category_needs_account(category) && old_account.is_none() {
            Err("salvage_wrong_account")
        } else {
            match category {
                SalvageCategory::Keys => {
                    match import_keys(state, &source, &work, &keys, password_text, start_network)
                        .await
                    {
                        Ok((done, created)) => {
                            created_account = created;
                            Ok(done)
                        }
                        Err(error) => Err(error),
                    }
                }
                SalvageCategory::Identity => Ok(SalvageCategoryDone::skipped()),
                SalvageCategory::Profile
                | SalvageCategory::Friends
                | SalvageCategory::Blocks
                | SalvageCategory::Spaces
                | SalvageCategory::BackupBuddies
                | SalvageCategory::HeldCopies => {
                    if let Some(done) = account_outcome.clone() {
                        Ok(done)
                    } else if let Some(error) = account_failure {
                        Err(error)
                    } else {
                        match import_account(state, &source, &work, &keys, password_text, &journal)
                            .await
                        {
                            Ok(done) => {
                                account_outcome = Some(done.clone());
                                Ok(done)
                            }
                            Err(error) => {
                                account_failure = Some(error);
                                Err(error)
                            }
                        }
                    }
                }
                SalvageCategory::DmHistory => {
                    import_dm(
                        state,
                        database.as_deref(),
                        &source,
                        &keys,
                        password_text,
                        &work,
                    )
                    .await
                }
                SalvageCategory::Settings => import_settings(state, &source, &directory).await,
                SalvageCategory::Mailbox => Ok(SalvageCategoryDone::noted(
                    SalvageNoteCode::ReissuedAfterDeviceChange,
                )),
                SalvageCategory::SentFiles => import_files(state, &source, &work).await,
            }
        };
        if created_account {
            journal.created_account = true;
        }
        if SALVAGE_CANCEL.load(Ordering::Acquire) {
            // A category stopped by the cancel is not complete: a resume imports it again,
            // idempotently, instead of leaving its remaining rows behind.
            break;
        }
        match outcome {
            Ok(done) => {
                journal.failed.remove(&name);
                journal.completed.insert(name, done);
                journal.updated_at_ms = now_ms();
                let _ = save_journal(&directory, &journal);
            }
            Err(error) => {
                first_error.get_or_insert(error);
                journal.failed.insert(name);
                journal.error = Some(error.to_owned());
                journal.updated_at_ms = now_ms();
                let _ = save_journal(&directory, &journal);
            }
        }
    }
    let cancelled = SALVAGE_CANCEL.load(Ordering::Acquire);
    let ended = if cancelled {
        SalvageState::Cancelled
    } else if first_error.is_some() {
        SalvageState::Failed
    } else {
        SalvageState::Completed
    };
    // A recovered account is usable as soon as its device is installed: start the account
    // network that would otherwise wait for the person's next app start. The job still reads
    // importing while it starts, so a finished status always means a running account.
    if matches!(*state.account.lock_unpoisoned(), StartupAccount::Ready(_)) {
        let _ = state.start_network().await;
    }
    finish_job(&directory, &mut journal, ended);
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

async fn import_keys(
    state: &DesktopState,
    source: &Path,
    work: &Path,
    keys: &SalvageKeys,
    password: Option<&str>,
    start_network: &mut (dyn FnMut() + Send),
) -> Result<(SalvageCategoryDone, bool), &'static str> {
    if state
        .app
        .store()
        .local_identity()
        .map_err(|_| "salvage_store_unreadable")?
        .is_some()
    {
        return Ok((
            SalvageCategoryDone::noted(SalvageNoteCode::AccountAlreadyRestored),
            false,
        ));
    }
    if !keys.has_root() {
        return Err("salvage_root_unreadable");
    }
    let root = if keys.root_needs_password() {
        let password = password.ok_or("salvage_password_required")?;
        keys.unlock_root_password(
            source,
            work,
            &hub_crypto::VaultPassword::new(password),
            now_ms(),
        )
        .map_err(|_| "salvage_root_unreadable")?
    } else {
        keys.unlock_root_platform(source)
            .await
            .map_err(|_| "salvage_keystore_unavailable")?
    };
    let words = root.backup_words();
    state
        .import_account_with_password(
            words.to_string(),
            password.map(|password| Zeroizing::new(password.to_owned())),
        )
        .await
        .map_err(|_| "salvage_restore_failed")?;
    // The command path starts the network for a staged restore; salvage must do the same, or
    // nothing ever drives the restore driver and the account stays pending. Spawned, not
    // awaited: the driver may wait for a source indefinitely, and the job's own wait is bounded.
    start_network();
    wait_for_ready_account(state).await?;
    Ok((SalvageCategoryDone::imported(), true))
}

/// A restore begins with the identity installed but the account still `Restoring`, while the
/// restore service owns the store. An adoption is safe only after the desktop hands the account
/// off as Ready, whether this run performed the keys step or a resume finds them already there.
async fn wait_for_restore_handoff(state: &DesktopState) -> Result<(), &'static str> {
    if !matches!(
        *state.account.lock_unpoisoned(),
        StartupAccount::Restoring(_)
    ) {
        return Ok(());
    }
    wait_for_ready_account(state).await
}

/// A restored identity exists before the desktop hands the account off as Ready, while the restore
/// service still owns the store. The account body is imported only after that handoff: a view
/// rebuild during the restore loses to the restore's own writes.
async fn wait_for_ready_account(state: &DesktopState) -> Result<(), &'static str> {
    for _ in 0..1_200 {
        if SALVAGE_CANCEL.load(Ordering::Acquire) {
            return Err("salvage_cancelled");
        }
        if matches!(*state.account.lock_unpoisoned(), StartupAccount::Ready(_)) {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    Err("salvage_restore_timeout")
}

async fn import_account(
    state: &DesktopState,
    source: &Path,
    work: &Path,
    keys: &SalvageKeys,
    password: Option<&str>,
    journal: &SalvageJournal,
) -> Result<SalvageCategoryDone, &'static str> {
    wait_for_restore_handoff(state).await?;
    let root = if keys.root_needs_password() {
        let password = password.ok_or("salvage_password_required")?;
        keys.unlock_root_password(
            source,
            work,
            &hub_crypto::VaultPassword::new(password),
            now_ms(),
        )
        .map_err(|_| "salvage_root_unreadable")?
    } else {
        keys.unlock_root_platform(source)
            .await
            .map_err(|_| "salvage_keystore_unavailable")?
    };
    let export_root = root.duplicate().map_err(|_| "salvage_root_unreadable")?;
    let copy_root = work.join("old-account");
    let export_source = source.to_path_buf();
    let body = tokio::task::spawn_blocking(move || {
        hub_app::build_account_body(&export_source, &copy_root, &export_root)
    })
    .await
    .map_err(|_| "salvage_account_unreadable")?
    .map_err(|_| "salvage_account_unreadable")?;
    let adoption = state
        .app
        .salvage_adopt_account_body(&root, &body.bytes, adoption_restores(journal))
        .or_else(|first| {
            tracing::warn!(
                ?first,
                "salvage: the restored account body was refused; merging it instead"
            );
            state
                .app
                .salvage_adopt_account_body(&root, &body.bytes, false)
        })
        .map_err(|error| {
            tracing::warn!(?error, "salvage: the old account body could not be adopted");
            "salvage_account_import_failed"
        })?;
    Ok(SalvageCategoryDone {
        read: (adoption.contacts
            + adoption.account_records_merged
            + adoption.blocks
            + adoption.spaces) as u64,
        skipped: (adoption.contacts_failed + adoption.account_records_left) as u64,
        ..SalvageCategoryDone::imported()
    })
}

async fn import_dm(
    state: &DesktopState,
    database: Option<&Path>,
    source: &Path,
    keys: &SalvageKeys,
    password: Option<&str>,
    work: &Path,
) -> Result<SalvageCategoryDone, &'static str> {
    wait_for_restore_handoff(state).await?;
    let Some(database) = database else {
        return Ok(SalvageCategoryDone::noted(
            SalvageNoteCode::DatabaseUnreadable,
        ));
    };
    let old_device =
        if keys.device_protector() == Some(hub_crypto::VaultProtectorKind::PasswordArgon2id) {
            let password = password.ok_or("salvage_password_required")?;
            keys.unlock_device_password(
                source,
                work,
                &hub_crypto::VaultPassword::new(password),
                now_ms(),
            )
            .map_err(|_| "salvage_device_unreadable")?
        } else {
            keys.unlock_device_platform(source)
                .await
                .map_err(|_| "salvage_device_unreadable")?
        };
    let new_device = match state.app.unlock_local_device_platform_user().await {
        Ok(device) => device,
        Err(_) => {
            let password = password.ok_or("salvage_password_required")?;
            state
                .app
                .unlock_local_device_password(&hub_crypto::VaultPassword::new(password), now_ms())
                .map_err(|_| "salvage_device_locked")?
        }
    };
    let account = state
        .app
        .store()
        .local_identity()
        .map_err(|_| "salvage_store_unreadable")?
        .ok_or("salvage_account_unreadable")?
        .account_id();
    let app = std::sync::Arc::clone(&state.app);
    let database = database.to_path_buf();
    let old_device = old_device
        .duplicate()
        .map_err(|_| "salvage_device_unreadable")?;
    let new_device = new_device.into_shared_signing_device();
    let now = now_ms();
    let report = tokio::task::spawn_blocking(move || {
        app.salvage_import_dm_history(
            &database,
            account,
            old_device.device(),
            &new_device,
            now,
            || SALVAGE_CANCEL.load(Ordering::Acquire),
            |_| {},
        )
    })
    .await
    .map_err(|_| {
        tracing::warn!("salvage: the old DM archive import task failed");
        "salvage_dm_import_failed"
    })?
    .map_err(|error| {
        tracing::warn!(?error, "salvage: the old DM archive could not be imported");
        match error {
            hub_store::salvage::dm::SalvageDmError::WrongAccount => "salvage_wrong_account",
            _ => "salvage_dm_import_failed",
        }
    })?;
    Ok(SalvageCategoryDone {
        read: report.messages
            + report.edits
            + report.reactions
            + report.deletes
            + report.read_cursors,
        damaged: report.damaged,
        skipped: report.skipped,
        bytes: 0,
        ..SalvageCategoryDone::imported()
    })
}

/// Counts one existing settings file as imported or refused; a missing file is not counted.
fn tally_setting(path: &Path, imported: bool, read: &mut u64, skipped: &mut u64) {
    if !path.is_file() {
        return;
    }
    if imported {
        *read += 1;
    } else {
        *skipped += 1;
    }
}

/// Each settings file goes through the module that owns it, so its typed reader refuses a bad
/// value and its writer updates the in-memory owner. Relay, connection privacy and mailbox go
/// through the same setters the Settings screen calls, so their validation, provider
/// configuration and network restart happen. `push-settings.json` is left out: that owner
/// stores the device's push registration opaquely and has no typed file reader.
async fn import_settings(
    state: &DesktopState,
    source: &Path,
    destination: &Path,
) -> Result<SalvageCategoryDone, &'static str> {
    let mut read = 0;
    let mut skipped = 0;

    let path = source.join("relay-settings.json");
    if path.is_file() {
        let imported = match read_settings_file::<super::relay_settings::RelaySetting>(&path) {
            Ok(Some(setting)) => state.set_relay_settings(setting).await.is_ok(),
            _ => false,
        };
        tally_setting(&path, imported, &mut read, &mut skipped);
    }

    let path = source.join("presence-settings.json");
    tally_setting(
        &path,
        state.presence_settings.import_salvaged(&path, now_ms()),
        &mut read,
        &mut skipped,
    );

    let path = source.join("connection-privacy.json");
    if path.is_file() {
        let imported = match state.connection_privacy.read_salvaged(&path) {
            Some(choice) => state.connection_privacy_set(choice).await.is_ok(),
            None => false,
        };
        tally_setting(&path, imported, &mut read, &mut skipped);
    }

    let path = source.join("screen-share-settings.json");
    tally_setting(
        &path,
        state.screen_share.import_salvaged(&path),
        &mut read,
        &mut skipped,
    );

    let path = source.join("voice-settings.json");
    let imported = state.voice.import_salvaged(&path).await;
    tally_setting(&path, imported, &mut read, &mut skipped);

    let path = source.join("voice-peer-volumes.json");
    tally_setting(
        &path,
        state.voice.import_peer_volumes_salvaged(&path),
        &mut read,
        &mut skipped,
    );

    let path = source.join(super::scoped_voice::SOUNDBOARD_FAVOURITES_FILE);
    tally_setting(
        &path,
        state.voice.import_soundboard_favourites_salvaged(&path),
        &mut read,
        &mut skipped,
    );

    let local_device = state
        .app
        .store()
        .local_identity()
        .ok()
        .flatten()
        .map(|identity| {
            (
                hex_device(identity.device_id()),
                identity.device_generation(),
            )
        });
    let path = source.join("device-book.json");
    tally_setting(
        &path,
        state.device_book.import_salvaged(&path, local_device),
        &mut read,
        &mut skipped,
    );

    let path = source.join("space-relay-trust.json");
    tally_setting(
        &path,
        state.space_relay_trust.import_salvaged(&path),
        &mut read,
        &mut skipped,
    );

    let path = source.join("dm-call-log.json");
    tally_setting(
        &path,
        state.dm_calls.import_log_salvaged(&path),
        &mut read,
        &mut skipped,
    );

    let path = source.join("backup-settings.json");
    tally_setting(
        &path,
        super::backup_production::import_backup_settings(destination, &path),
        &mut read,
        &mut skipped,
    );

    let path = source.join("backup-preferences.json");
    tally_setting(
        &path,
        state.import_backup_preferences_salvaged(&path),
        &mut read,
        &mut skipped,
    );

    let path = source.join("mailbox-settings.json");
    if path.is_file() {
        let imported = match state.mailbox_settings.read_salvaged(&path) {
            Some(setting) => state.apply_mailbox_setting(setting, None).await.is_ok(),
            None => false,
        };
        tally_setting(&path, imported, &mut read, &mut skipped);
    }

    state.apply_presence_settings();
    let outcome = if read > 0 {
        SalvageCategoryDone::imported()
    } else {
        SalvageCategoryDone::skipped()
    };
    Ok(SalvageCategoryDone {
        read,
        skipped,
        ..outcome
    })
}

/// Headroom kept free beyond a copy's exact source size.
const COPY_HEADROOM_BYTES: u64 = 32 * 1024 * 1024;

/// One old blob to import, and which owners it had that this account may keep.
#[derive(Clone, Copy)]
struct SalvageBlob {
    bytes: u64,
    /// The DM content this account sent, when it did.
    content: Option<hub_core::ids::ContentId>,
    /// The Space upload this account made, when it did.
    scoped: Option<hub_core::ids::ContentId>,
}

/// The content ids the old store kept an outgoing-transfer reference for. `Content` alone also
/// covers downloaded files, so only these are this account's own sent files.
fn outgoing_content_ids(
    pins: &[hub_store::ContentPinRecord],
) -> std::collections::BTreeSet<hub_core::ids::ContentId> {
    pins.iter()
        .filter(|pin| {
            pin.references
                .iter()
                .any(|reference| reference.reason == hub_store::ContentPinReason::OutgoingTransfer)
        })
        .map(|pin| pin.content_id)
        .collect()
}

/// The old blobs worth importing: this account's sent DM files and its own Space uploads.
/// Downloads (`Content` without an outgoing reference) and copies of other people's files stay.
fn salvage_blobs(
    custody: Vec<hub_store::PhysicalBlobCustody>,
    sent: &std::collections::BTreeSet<hub_core::ids::ContentId>,
) -> BTreeMap<[u8; 32], SalvageBlob> {
    let mut blobs = BTreeMap::new();
    for blob in custody {
        let entry = blobs
            .entry(*blob.record.key.as_bytes())
            .or_insert(SalvageBlob {
                bytes: blob.record.exact_bytes,
                content: None,
                scoped: None,
            });
        for owner in blob.owners {
            match owner {
                hub_store::PhysicalBlobOwnerKind::Content(content_id)
                    if sent.contains(&content_id) =>
                {
                    entry.content = Some(content_id);
                }
                hub_store::PhysicalBlobOwnerKind::ScopedAttachment(content_id) => {
                    entry.scoped = Some(content_id);
                }
                _ => {}
            }
        }
    }
    blobs.retain(|_, blob| blob.content.is_some() || blob.scoped.is_some());
    blobs
}

/// Whether `free` holds `needed` plus the copy headroom.
fn has_copy_space(free: u64, needed: u64) -> bool {
    free >= needed.saturating_add(COPY_HEADROOM_BYTES)
}

/// The bytes below `path`, never following a link.
fn source_tree_bytes(path: &Path) -> u64 {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return 0;
    };
    if metadata.file_type().is_symlink() {
        return 0;
    }
    if metadata.is_file() {
        return metadata.len();
    }
    let Ok(rows) = fs::read_dir(path) else {
        return 0;
    };
    rows.flatten()
        .map(|entry| source_tree_bytes(&entry.path()))
        .fold(0, u64::saturating_add)
}

/// Copies a tree into a temporary name and renames it when complete. A crash midway leaves the
/// partial copy, which the next run replaces; a half copy is never read as the real thing.
fn copy_tree_atomic(source: &Path, destination: &Path) -> std::io::Result<()> {
    if destination.is_dir() {
        return Ok(());
    }
    let partial = destination.with_file_name(format!(
        "{}.partial",
        destination
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "copy".to_owned())
    ));
    match fs::symlink_metadata(&partial) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            delete_tree_no_links(&partial)?;
        }
        Ok(_) => fs::remove_file(&partial)?,
        Err(_) => {}
    }
    if let Err(error) = copy_tree_no_links(source, &partial) {
        let _ = delete_tree_no_links(&partial);
        return Err(error);
    }
    match fs::rename(&partial, destination) {
        Ok(()) => Ok(()),
        Err(_) if destination.is_dir() => {
            let _ = delete_tree_no_links(&partial);
            Ok(())
        }
        Err(error) => Err(error),
    }
}

/// B7: this account's own sent DM files and own Space uploads are streamed through the normal
/// verified import. Downloads and other people's copies are left for the network.
async fn import_files(
    state: &DesktopState,
    source: &Path,
    work: &Path,
) -> Result<SalvageCategoryDone, &'static str> {
    let old_store = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        hub_store::Store::open(Some(work))
    })) {
        Ok(Ok(store)) => store,
        Ok(Err(_)) | Err(_) => {
            return Ok(SalvageCategoryDone::noted(
                SalvageNoteCode::DatabaseUnreadable,
            ));
        }
    };
    let Ok(custody) = old_store.physical_blobs().custody() else {
        return Ok(SalvageCategoryDone::noted(
            SalvageNoteCode::FileIndexUnreadable,
        ));
    };
    let sent = outgoing_content_ids(&old_store.content_pins().list().unwrap_or_default());
    // The old content store is encrypted under the old folder's key, which its copy carries.
    let old_key = old_store.data_key().clone();
    drop(old_store);
    let blobs = salvage_blobs(custody, &sent);
    if blobs.is_empty() {
        return Ok(SalvageCategoryDone::skipped());
    }
    let old_root = source.join(super::CONTENT_BLOB_DIRECTORY);
    if !old_root.is_dir() {
        return Ok(SalvageCategoryDone {
            skipped: blobs.len() as u64,
            ..SalvageCategoryDone::noted(SalvageNoteCode::FileStoreMissing)
        });
    }
    tokio::fs::create_dir_all(work)
        .await
        .map_err(|_| "salvage_files_unreadable")?;
    let work = work.to_path_buf();
    let blobs_root = work.join("old-blobs");
    let copy_root = blobs_root.clone();
    let copy_work = work.clone();
    tokio::task::spawn_blocking(move || {
        let free =
            hub_store::salvage::free_space(&copy_work).map_err(|_| "salvage_files_unreadable")?;
        if !has_copy_space(free, source_tree_bytes(&old_root)) {
            return Err("salvage_disk_full");
        }
        copy_tree_atomic(&old_root, &copy_root).map_err(|_| "salvage_files_unreadable")
    })
    .await
    .map_err(|_| "salvage_files_unreadable")??;
    let old_blobs = hub_net::FilesystemBlobStore::load_with_key(&blobs_root, &old_key)
        .await
        .map_err(|_| "salvage_files_unreadable")?;
    let temp_root = work.join("files");
    tokio::fs::create_dir_all(&temp_root)
        .await
        .map_err(|_| "salvage_files_unreadable")?;
    let mut read = 0;
    let mut skipped = 0;
    let mut bytes: u64 = 0;
    for (hash, blob) in blobs {
        let hash = hub_core::ids::CiphertextBlobHash::from_bytes(hash);
        let temporary = temp_root.join(format!(
            "{}.ciphertext",
            data_encoding::HEXLOWER.encode(hash.as_bytes())
        ));
        let imported = async {
            let (_, mut reader) = old_blobs
                .open_verified_ciphertext(hash)
                .await
                .map_err(|_| "salvage_files_unreadable")?;
            let mut file = tokio::fs::File::create(&temporary)
                .await
                .map_err(|_| "salvage_files_unreadable")?;
            tokio::io::copy(&mut reader, &mut file)
                .await
                .map_err(|_| "salvage_files_unreadable")?;
            drop(file);
            let new_blobs = state.content_blobs.lock().await;
            let target = new_blobs
                .as_ref()
                .ok_or("salvage_content_store_unavailable")?;
            match (blob.content, blob.scoped) {
                (Some(content_id), _) => target
                    .import_pinned_ciphertext(&temporary, content_id)
                    .await
                    .map_err(|_| "salvage_files_import_failed")?,
                (None, Some(content_id)) => target
                    .import_pinned_scoped_attachment_ciphertext(
                        &temporary, content_id, hash, blob.bytes,
                    )
                    .await
                    .map_err(|_| "salvage_files_import_failed")?,
                (None, None) => return Ok::<(), &'static str>(()),
            };
            Ok::<(), &'static str>(())
        }
        .await;
        let _ = tokio::fs::remove_file(&temporary).await;
        if imported.is_err() {
            skipped += 1;
            continue;
        }
        let now = now_ms();
        let mut referenced = false;
        if let Some(content_id) = blob.content {
            let reference = hub_store::ContentPinReference {
                owner_id: hub_store::dm_pin_owner(
                    hub_crypto::LocalMessageDirection::Outgoing,
                    content_id,
                ),
                reason: hub_store::ContentPinReason::OutgoingTransfer,
                created_at_ms: now,
                expires_at_ms: None,
                retain_until_ms: now,
            };
            if state
                .app
                .store()
                .content_pins()
                .add_reference(content_id, hash, blob.bytes, reference, now)
                .is_ok()
            {
                referenced = true;
            }
        }
        if let Some(content_id) = blob.scoped
            && state
                .app
                .store()
                .physical_blobs()
                .add_owner(
                    hub_store::PhysicalBlobKey::from_bytes(*hash.as_bytes()),
                    blob.bytes,
                    hub_store::PhysicalBlobOwner {
                        kind: hub_store::PhysicalBlobOwnerKind::ScopedAttachment(content_id),
                    },
                    now,
                )
                .is_ok()
        {
            referenced = true;
        }
        if referenced {
            read += 1;
            bytes = bytes.saturating_add(blob.bytes);
        } else {
            skipped += 1;
        }
    }
    Ok(SalvageCategoryDone {
        read,
        skipped,
        bytes,
        ..SalvageCategoryDone::imported()
    })
}

fn copy_tree_no_links(source: &Path, destination: &Path) -> std::io::Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    if metadata.file_type().is_symlink() {
        return Ok(());
    }
    if metadata.is_file() {
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(source, destination)?;
        return Ok(());
    }
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)?.flatten() {
        let name = entry.file_name();
        copy_tree_no_links(&entry.path(), &destination.join(name))?;
    }
    Ok(())
}

fn work_name(source: &Path) -> String {
    let name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "old".to_owned());
    let mut safe = String::with_capacity(name.len());
    for character in name.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
            safe.push(character);
        } else {
            safe.push('_');
        }
    }
    let hash = blake3::hash(name.as_bytes());
    format!("{safe}-{}", &hash.to_hex()[..8])
}

fn hex_account(account: AccountId) -> String {
    data_encoding::HEXLOWER.encode(account.as_bytes())
}

fn hex_device(device: hub_core::ids::DeviceId) -> String {
    data_encoding::HEXLOWER.encode(device.as_bytes())
}

fn directory_bytes(path: &Path) -> u64 {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return 0;
    };
    if metadata.file_type().is_symlink() {
        return 0;
    }
    if metadata.is_file() {
        return metadata.len();
    }
    let Ok(rows) = fs::read_dir(path) else {
        return 0;
    };
    rows.flatten()
        .take(MAX_OLD_DATA_ENTRIES)
        .map(|entry| directory_bytes(&entry.path()))
        .fold(0, u64::saturating_add)
}

/// Removes `salvage-work/`, first destroying every vault copy under it at any depth. A missing
/// work folder is fine.
fn cleanup_work(work: &Path) {
    let Ok(metadata) = fs::symlink_metadata(work) else {
        return;
    };
    if metadata.file_type().is_symlink() {
        let _ = fs::remove_file(work);
        return;
    }
    let _ = destroy_vault_copies(work);
    let _ = delete_tree_no_links(work);
}

/// Destroys each `vault` folder below `path`, deepest first, without following links.
fn destroy_vault_copies(path: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(path)?.flatten() {
        let child = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&child) else {
            continue;
        };
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            continue;
        }
        if entry.file_name() == "vault" {
            destroy_keys_literal(path)?;
        } else {
            destroy_vault_copies(&child)?;
        }
    }
    Ok(())
}

/// Destroys the vault files by literal path, then the now-empty vault folder. Never follows a
/// link, so a junction beside the old folder cannot make the wipe reach another tree.
fn destroy_keys_literal(data_dir: &Path) -> std::io::Result<()> {
    let vault = data_dir.join("vault");
    let Ok(metadata) = fs::symlink_metadata(&vault) else {
        return Ok(());
    };
    if metadata.file_type().is_symlink() {
        fs::remove_file(&vault)?;
        return Ok(());
    }
    if !metadata.is_dir() {
        fs::remove_file(&vault)?;
        return Ok(());
    }
    for entry in fs::read_dir(&vault)?.flatten() {
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.is_dir() && !metadata.file_type().is_symlink() {
            delete_tree_no_links(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
    }
    fs::remove_dir(&vault)
}

fn delete_tree_no_links(path: &Path) -> std::io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || metadata.is_file() {
        return fs::remove_file(path);
    }
    for entry in fs::read_dir(path)?.flatten() {
        delete_tree_no_links(&entry.path())?;
    }
    fs::remove_dir(path)
}

/// Writes the request file the move leaves for the next start. Called by startup recovery.
pub(crate) fn write_move_request(data_dir: &Path, moved: &Path) -> std::io::Result<()> {
    write_source_request(data_dir, moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_source_is_unavailable_not_an_error() {
        let directory = tempfile::tempdir().unwrap();
        let status = status_from_source(resolve_source(directory.path()));
        assert_eq!(status.state, "unavailable");
        assert!(status.source.is_none());
    }

    #[test]
    fn a_source_request_must_name_a_moved_aside_sibling() {
        let parent = tempfile::tempdir().unwrap();
        let data = parent.path().join("data");
        fs::create_dir_all(&data).unwrap();
        let moved = parent.path().join("data.moved-20260101-000000");
        fs::create_dir_all(&moved).unwrap();
        write_source_request(&data, &moved).unwrap();
        assert_eq!(read_source_request(&data), Some(moved.clone()));

        let elsewhere = tempfile::tempdir().unwrap();
        fs::create_dir_all(elsewhere.path().join("data.moved-20260102-000000")).unwrap();
        write_source_request(&data, elsewhere.path()).unwrap();
        assert_eq!(read_source_request(&data), None);

        let named_wrong = parent.path().join("some-other-folder");
        fs::create_dir_all(&named_wrong).unwrap();
        write_source_request(&data, &named_wrong).unwrap();
        assert_eq!(read_source_request(&data), None);
    }

    #[test]
    fn the_journal_keeps_completed_categories_across_a_restart() {
        let directory = tempfile::tempdir().unwrap();
        let journal = SalvageJournal {
            source: "old".to_owned(),
            state: SalvageState::Importing,
            selected: vec!["friends".to_owned(), "dm_history".to_owned()],
            completed: BTreeMap::from([(
                "friends".to_owned(),
                SalvageCategoryDone {
                    read: 3,
                    ..SalvageCategoryDone::imported()
                },
            )]),
            failed: BTreeSet::new(),
            created_account: false,
            report: Some(SalvageReport::default()),
            account_id: None,
            old_device_id: None,
            old_device_generation: None,
            root_readable: false,
            root_needs_password: false,
            device_readable: false,
            error: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        save_journal(directory.path(), &journal).unwrap();
        let loaded = load_journal(directory.path()).expect("journal");
        assert_eq!(loaded.completed["friends"].read, 3);
        assert_eq!(
            loaded.completed["friends"].outcome,
            SalvageOutcome::Imported
        );
        assert_eq!(loaded.state, SalvageState::Importing);
    }

    #[test]
    fn every_category_row_states_what_it_actually_did() {
        use hub_store::salvage::CategoryReport;

        let mut journal = SalvageJournal {
            source: "old".to_owned(),
            state: SalvageState::Scanned,
            selected: Vec::new(),
            completed: BTreeMap::new(),
            failed: BTreeSet::new(),
            created_account: false,
            report: Some(SalvageReport::default()),
            account_id: None,
            old_device_id: None,
            old_device_generation: None,
            root_readable: false,
            root_needs_password: false,
            device_readable: false,
            error: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        };

        journal.completed.insert(
            SalvageCategory::Profile.as_str().to_owned(),
            SalvageCategoryDone::imported(),
        );
        journal.completed.insert(
            SalvageCategory::Mailbox.as_str().to_owned(),
            SalvageCategoryDone::noted(SalvageNoteCode::ReissuedAfterDeviceChange),
        );
        journal
            .failed
            .insert(SalvageCategory::Friends.as_str().to_owned());
        let report = journal.report.as_mut().expect("report");
        report.categories.insert(
            SalvageCategory::Blocks,
            CategoryReport {
                another_version: true,
                ..Default::default()
            },
        );
        report.categories.insert(
            SalvageCategory::Spaces,
            CategoryReport {
                unreadable: true,
                ..Default::default()
            },
        );
        report.categories.insert(
            SalvageCategory::HeldCopies,
            CategoryReport {
                not_found: true,
                ..Default::default()
            },
        );
        report.categories.insert(
            SalvageCategory::BackupBuddies,
            CategoryReport {
                read: 3,
                not_found: true,
                ..Default::default()
            },
        );

        assert_eq!(
            category_dto(SalvageCategory::Profile, &journal).outcome,
            SalvageOutcome::Imported
        );
        let mailbox = category_dto(SalvageCategory::Mailbox, &journal);
        assert_eq!(mailbox.outcome, SalvageOutcome::Noted);
        assert_eq!(
            mailbox.note_code,
            Some(SalvageNoteCode::ReissuedAfterDeviceChange)
        );
        assert_eq!(
            category_dto(SalvageCategory::Friends, &journal).outcome,
            SalvageOutcome::Failed
        );
        assert_eq!(
            category_dto(SalvageCategory::Blocks, &journal).outcome,
            SalvageOutcome::AnotherVersion
        );
        assert_eq!(
            category_dto(SalvageCategory::Spaces, &journal).outcome,
            SalvageOutcome::Unreadable
        );
        assert_eq!(
            category_dto(SalvageCategory::HeldCopies, &journal).outcome,
            SalvageOutcome::NotFound
        );
        // Rows were found even though one table is missing: the category is still importable.
        assert_eq!(
            category_dto(SalvageCategory::BackupBuddies, &journal).outcome,
            SalvageOutcome::Skipped
        );
        assert_eq!(
            category_dto(SalvageCategory::Settings, &journal).outcome,
            SalvageOutcome::Skipped
        );
        // The page's bridge parses this JSON field as a closed set, so pin its two-word name.
        assert_eq!(
            serde_json::to_value(category_dto(SalvageCategory::Blocks, &journal))
                .expect("category row")["outcome"],
            serde_json::json!("another_version")
        );
    }

    #[test]
    fn note_codes_serialize_as_their_snake_case_names() {
        for (code, serialized) in [
            (
                SalvageNoteCode::AccountAlreadyRestored,
                "account_already_restored",
            ),
            (SalvageNoteCode::DatabaseUnreadable, "database_unreadable"),
            (
                SalvageNoteCode::FileIndexUnreadable,
                "file_index_unreadable",
            ),
            (SalvageNoteCode::FileStoreMissing, "file_store_missing"),
            (
                SalvageNoteCode::ReissuedAfterDeviceChange,
                "reissued_after_device_change",
            ),
        ] {
            assert_eq!(serde_json::to_value(code).unwrap(), serialized);
        }
    }

    #[test]
    fn an_unreadable_old_account_leaves_keys_and_settings_independent() {
        for category in [
            SalvageCategory::Keys,
            SalvageCategory::Identity,
            SalvageCategory::Settings,
            SalvageCategory::Mailbox,
        ] {
            assert!(!category_needs_account(category), "{category:?}");
        }
        for category in [
            SalvageCategory::Profile,
            SalvageCategory::Friends,
            SalvageCategory::Blocks,
            SalvageCategory::Spaces,
            SalvageCategory::DmHistory,
            SalvageCategory::BackupBuddies,
            SalvageCategory::HeldCopies,
            SalvageCategory::SentFiles,
        ] {
            assert!(category_needs_account(category), "{category:?}");
        }
    }

    #[test]
    fn an_account_recovery_selection_ends_with_the_mailbox_note() {
        assert_eq!(
            with_mailbox_note(vec!["keys".to_owned(), "friends".to_owned()], false),
            vec![
                "keys".to_owned(),
                "friends".to_owned(),
                "mailbox".to_owned()
            ]
        );
        // A resume after the keys already created the account still notes it.
        assert_eq!(
            with_mailbox_note(vec!["friends".to_owned()], true),
            vec!["friends".to_owned(), "mailbox".to_owned()]
        );
        // A local-only import changes no device, so the mailbox is not reissued.
        assert_eq!(
            with_mailbox_note(vec!["settings".to_owned()], false),
            vec!["settings".to_owned()]
        );
        // A selection that already names it never adds it twice.
        assert_eq!(
            with_mailbox_note(vec!["keys".to_owned(), "mailbox".to_owned()], false),
            vec!["keys".to_owned(), "mailbox".to_owned()]
        );
    }

    #[test]
    fn adoption_restores_only_when_this_job_created_the_account() {
        let directory = tempfile::tempdir().unwrap();
        let mut journal = SalvageJournal {
            source: "old".to_owned(),
            state: SalvageState::Importing,
            selected: vec!["friends".to_owned()],
            completed: BTreeMap::new(),
            failed: BTreeSet::new(),
            created_account: false,
            report: Some(SalvageReport::default()),
            account_id: None,
            old_device_id: None,
            old_device_generation: None,
            root_readable: true,
            root_needs_password: false,
            device_readable: true,
            error: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        // The account already had state: even a completed Keys category merges.
        journal.completed.insert(
            SalvageCategory::Keys.as_str().to_owned(),
            SalvageCategoryDone::imported(),
        );
        assert!(!adoption_restores(&journal));
        // This run created the account from the old keys: the body restores.
        journal.created_account = true;
        assert!(adoption_restores(&journal));

        // A resume reads the same decision back from the journal.
        save_journal(directory.path(), &journal).unwrap();
        let resumed = load_journal(directory.path()).expect("journal");
        assert!(adoption_restores(&resumed));
        journal.created_account = false;
        save_journal(directory.path(), &journal).unwrap();
        let resumed = load_journal(directory.path()).expect("journal");
        assert!(!adoption_restores(&resumed));
    }

    #[tokio::test]
    async fn importing_keys_into_an_existing_account_never_claims_creation() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let source = tempfile::tempdir().unwrap();
        let keys = SalvageKeys::read(source.path()).unwrap();

        let (done, created) = import_keys(
            &state,
            source.path(),
            &directory.path().join("work"),
            &keys,
            None,
            &mut || {},
        )
        .await
        .unwrap();

        assert!(!created);
        assert_eq!(done.outcome, SalvageOutcome::Noted);
        assert_eq!(
            done.note_code,
            Some(SalvageNoteCode::AccountAlreadyRestored)
        );
    }

    const IMPORT_TEST_PASSWORD: &str = "salvage import wait";

    /// Resets the process-wide cancel flag when a test that sets it ends, even on a panic.
    struct CancelFlagReset;

    impl Drop for CancelFlagReset {
        fn drop(&mut self) {
            SALVAGE_CANCEL.store(false, Ordering::Release);
        }
    }

    /// The tests that observe the process-wide cancel flag must not overlap with a test that
    /// sets it, or one sees the other's cancel.
    static CANCEL_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    async fn cancel_test_lock() -> tokio::sync::MutexGuard<'static, ()> {
        CANCEL_TEST_LOCK.lock().await
    }

    /// An old data folder whose root vault holds the standard test words behind a password.
    fn old_account_vault() -> (tempfile::TempDir, SalvageKeys) {
        const WORDS: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        let source = tempfile::tempdir().unwrap();
        let mnemonic = hub_crypto::AccountMnemonic::import(WORDS).unwrap();
        let mut entropy = hub_crypto::OsEntropy;
        let record = hub_crypto::VaultRecord::seal_root_password(
            &mnemonic,
            &hub_crypto::VaultPassword::new(IMPORT_TEST_PASSWORD),
            &mut entropy,
        )
        .unwrap();
        let store = hub_store::Store::open(Some(source.path())).unwrap();
        store
            .vault()
            .create(&record, hub_crypto::UnlockThrottle::default())
            .unwrap();
        drop(store);
        let keys = SalvageKeys::read(source.path()).unwrap();
        (source, keys)
    }

    /// The journal an import resumes: the old folder's keys, not yet completed.
    fn write_import_journal(directory: &Path, source: &Path, keys: &SalvageKeys) {
        let journal = SalvageJournal {
            source: source.to_string_lossy().into_owned(),
            state: SalvageState::Importing,
            selected: vec![SalvageCategory::Keys.as_str().to_owned()],
            completed: BTreeMap::new(),
            failed: BTreeSet::new(),
            created_account: false,
            report: None,
            account_id: keys.account_id().map(hex_account),
            old_device_id: None,
            old_device_generation: None,
            root_readable: keys.has_root(),
            root_needs_password: keys.root_needs_password(),
            device_readable: keys.has_device(),
            error: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        save_journal(directory, &journal).unwrap();
    }

    /// The job never waits on the restore driver itself: a restore no source answers ends the
    /// import with `salvage_restore_timeout` after the bounded wait instead of holding the job.
    #[tokio::test(start_paused = true)]
    async fn a_salvage_import_whose_restore_never_answers_times_out_instead_of_holding_the_job() {
        let _serialized = cancel_test_lock().await;
        let _cancel = CancelFlagReset;
        SALVAGE_CANCEL.store(false, Ordering::Release);
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let (source, keys) = old_account_vault();
        write_import_journal(directory.path(), source.path(), &keys);
        let began = tokio::time::Instant::now();

        let result = run_import_state(
            &state,
            Some(Zeroizing::new(IMPORT_TEST_PASSWORD.to_owned())),
            &mut || {},
        )
        .await;

        assert_eq!(result, Err("salvage_restore_timeout"));
        let waited = began.elapsed();
        assert!(
            waited >= std::time::Duration::from_secs(120)
                && waited < std::time::Duration::from_secs(121),
            "the import waited {waited:?}, not its 120 s bound"
        );
        let journal = load_journal(directory.path()).expect("journal");
        assert_eq!(journal.state, SalvageState::Failed);
        assert_eq!(journal.error.as_deref(), Some("salvage_restore_timeout"));
    }

    /// A cancel that arrives while the job waits for the restored device ends the job there.
    #[tokio::test(start_paused = true)]
    async fn a_cancel_during_the_restore_wait_ends_cancelled() {
        let _serialized = cancel_test_lock().await;
        let _cancel = CancelFlagReset;
        SALVAGE_CANCEL.store(false, Ordering::Release);
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let (source, keys) = old_account_vault();
        write_import_journal(directory.path(), source.path(), &keys);
        let mut start_network = || SALVAGE_CANCEL.store(true, Ordering::Release);

        let result = run_import_state(
            &state,
            Some(Zeroizing::new(IMPORT_TEST_PASSWORD.to_owned())),
            &mut start_network,
        )
        .await;

        assert_eq!(result, Ok(()));
        let journal = load_journal(directory.path()).expect("journal");
        assert_eq!(journal.state, SalvageState::Cancelled);
    }

    /// S4: a resume finds the identity already installed and skips the keys step. The adoption
    /// itself must still wait for the restore handoff, never writing while the account is
    /// `Restoring`; a wait only in `import_keys` left that resume path open.
    #[tokio::test(start_paused = true)]
    async fn a_resumed_adoption_waits_for_the_restore_handoff() {
        let _serialized = cancel_test_lock().await;
        let _cancel = CancelFlagReset;
        SALVAGE_CANCEL.store(false, Ordering::Release);
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let (source, keys) = old_account_vault();
        let account = keys.account_id().expect("the old vault names its account");
        *state.account.lock_unpoisoned() = StartupAccount::Restoring(account);
        write_import_journal(directory.path(), source.path(), &keys);
        let journal = load_journal(directory.path()).expect("journal");
        let began = tokio::time::Instant::now();

        let error = import_account(
            &state,
            source.path(),
            &directory.path().join("work"),
            &keys,
            Some(IMPORT_TEST_PASSWORD),
            &journal,
        )
        .await
        .expect_err("the restore never handed the account off");

        assert_eq!(error, "salvage_restore_timeout");
        let waited = began.elapsed();
        assert!(
            waited >= std::time::Duration::from_secs(120)
                && waited < std::time::Duration::from_secs(121),
            "the resumed adoption waited {waited:?}, not the restore's 120 s bound"
        );
    }

    #[tokio::test]
    async fn dm_history_without_a_database_finishes_noted() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let source = tempfile::tempdir().unwrap();
        let keys = SalvageKeys::read(source.path()).unwrap();

        let done = import_dm(
            &state,
            None,
            source.path(),
            &keys,
            None,
            &directory.path().join("work"),
        )
        .await
        .unwrap();

        assert_eq!(done.outcome, SalvageOutcome::Noted);
        assert_eq!(done.note_code, Some(SalvageNoteCode::DatabaseUnreadable));
    }

    #[tokio::test]
    async fn sent_files_with_nothing_of_ours_finish_skipped() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let source = tempfile::tempdir().unwrap();
        let work = directory.path().join("work");
        fs::create_dir_all(&work).unwrap();

        let done = import_files(&state, source.path(), &work).await.unwrap();

        assert_eq!(done.outcome, SalvageOutcome::Skipped);
    }

    #[tokio::test]
    async fn sent_files_without_the_old_blob_folder_finish_noted() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let source = tempfile::tempdir().unwrap();
        let work = directory.path().join("work");
        fs::create_dir_all(&work).unwrap();

        // One outgoing content pin that is ours: the old store knows a blob worth importing,
        // but the old folder has no content-blobs directory to read it from.
        let record = pin(7, Some(hub_store::ContentPinReason::OutgoingTransfer));
        let old_store = hub_store::Store::open(Some(&work)).unwrap();
        old_store
            .content_pins()
            .add_reference(
                record.content_id,
                record.hash,
                record.ciphertext_bytes,
                record.references[0].clone(),
                record.references[0].created_at_ms,
            )
            .unwrap();
        drop(old_store);

        let done = import_files(&state, source.path(), &work).await.unwrap();

        assert_eq!(done.outcome, SalvageOutcome::Noted);
        assert_eq!(done.note_code, Some(SalvageNoteCode::FileStoreMissing));
        assert_eq!(done.skipped, 1);
    }

    #[tokio::test]
    async fn sent_files_with_a_garbage_database_finish_noted() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let source = tempfile::tempdir().unwrap();
        let work = directory.path().join("work");
        fs::create_dir_all(&work).unwrap();
        fs::write(work.join("hub.redb"), b"not a database").unwrap();

        let done = import_files(&state, source.path(), &work).await.unwrap();

        assert_eq!(done.outcome, SalvageOutcome::Noted);
        assert_eq!(done.note_code, Some(SalvageNoteCode::DatabaseUnreadable));
    }

    #[test]
    fn a_held_job_slot_refuses_a_second_claim() {
        release_job_slot();
        assert!(claim_job_slot());
        assert!(!claim_job_slot());
        release_job_slot();
    }

    #[test]
    fn a_scan_cannot_start_while_another_job_holds_the_slot() {
        release_job_slot();
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let held = claim_job_slot_guard().expect("the slot is free");
        let error = state.salvage_scan().unwrap_err();
        assert_eq!(error.code, "salvage_busy");
        drop(held);
        // The refused scan did not release a slot it did not hold.
        assert!(claim_job_slot());
        release_job_slot();
    }

    #[test]
    fn a_failed_job_removes_its_work_copies() {
        let directory = tempfile::tempdir().unwrap();
        let work = directory.path().join(WORK_DIR);
        fs::create_dir_all(work.join("old-account")).unwrap();
        fs::write(work.join("old-account").join("hub.redb"), b"db").unwrap();
        let mut journal = SalvageJournal {
            source: "old".to_owned(),
            state: SalvageState::Importing,
            selected: vec!["dm_history".to_owned()],
            completed: BTreeMap::new(),
            failed: BTreeSet::new(),
            created_account: false,
            report: Some(SalvageReport::default()),
            account_id: None,
            old_device_id: None,
            old_device_generation: None,
            root_readable: false,
            root_needs_password: false,
            device_readable: false,
            error: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        };

        finish_job(directory.path(), &mut journal, SalvageState::Failed);

        assert!(!work.exists());
        assert_eq!(
            load_journal(directory.path()).expect("journal").state,
            SalvageState::Failed
        );
    }

    #[test]
    fn an_importing_journal_without_a_live_job_fails_and_keeps_its_completed_categories() {
        let directory = tempfile::tempdir().unwrap();
        let journal = SalvageJournal {
            source: "old".to_owned(),
            state: SalvageState::Importing,
            selected: vec!["friends".to_owned(), "dm_history".to_owned()],
            completed: BTreeMap::from([(
                "friends".to_owned(),
                SalvageCategoryDone {
                    read: 3,
                    ..SalvageCategoryDone::imported()
                },
            )]),
            failed: BTreeSet::new(),
            created_account: false,
            report: Some(SalvageReport::default()),
            account_id: None,
            old_device_id: None,
            old_device_generation: None,
            root_readable: false,
            root_needs_password: false,
            device_readable: false,
            error: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        save_journal(directory.path(), &journal).unwrap();
        fail_interrupted_journal(directory.path());
        let loaded = load_journal(directory.path()).expect("journal");
        assert_eq!(loaded.state, SalvageState::Failed);
        assert_eq!(loaded.error.as_deref(), Some("salvage_import_failed"));
        assert_eq!(loaded.completed["friends"].read, 3);
        assert_eq!(loaded.selected, ["friends", "dm_history"]);
    }

    #[test]
    fn work_cleanup_destroys_nested_vault_copies_with_the_rest() {
        let directory = tempfile::tempdir().unwrap();
        let work = directory.path().join(WORK_DIR);
        let account = work.join("old-account");
        fs::create_dir_all(account.join("vault")).unwrap();
        fs::write(account.join("vault").join("root.vault"), b"key").unwrap();
        fs::write(account.join("hub.redb"), b"db").unwrap();
        fs::create_dir_all(work.join("old-blobs")).unwrap();
        fs::write(work.join("old-blobs").join("blob"), b"data").unwrap();

        cleanup_work(&work);

        assert!(!work.exists());
        cleanup_work(&work);
    }

    #[tokio::test]
    async fn a_salvaged_connection_privacy_choice_goes_through_the_network_setter() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state
            .network
            .lock()
            .await
            .configure(crate::network::DesktopNetworkConfig::configured(
                hub_net::EndpointMode::Public,
                hub_net::RelayChoice::Default,
                state.relay_status.clone(),
            ));
        let source = tempfile::tempdir().unwrap();
        let path = source.path().join("connection-privacy.json");

        std::fs::write(
            &path,
            br#"{"version":1,"value":{"connection_privacy":"private"}}"#,
        )
        .unwrap();
        let done = import_settings(&state, source.path(), &data_dir(&state))
            .await
            .unwrap();
        assert_eq!(done.read, 1);
        assert_eq!(done.outcome, SalvageOutcome::Imported);
        assert_eq!(
            state.network.lock().await.endpoint_mode(),
            hub_net::EndpointMode::RelayOnly
        );

        std::fs::write(
            &path,
            br#"{"version":1,"value":{"connection_privacy":"elsewhere"}}"#,
        )
        .unwrap();
        let done = import_settings(&state, source.path(), &data_dir(&state))
            .await
            .unwrap();
        assert_eq!(done.skipped, 1);
        assert_eq!(done.outcome, SalvageOutcome::Skipped);
        assert_eq!(
            state.network.lock().await.endpoint_mode(),
            hub_net::EndpointMode::RelayOnly
        );
    }

    #[tokio::test]
    async fn a_salvaged_relay_choice_goes_through_the_settings_setter() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.relay_settings.stub_probes(&[]);
        let source = tempfile::tempdir().unwrap();
        let path = source.path().join("relay-settings.json");

        std::fs::write(
            &path,
            br#"{"version":1,"value":{"choice":"custom","urls":["not a relay url"]}}"#,
        )
        .unwrap();
        let done = import_settings(&state, source.path(), &data_dir(&state))
            .await
            .unwrap();
        assert_eq!(done.skipped, 1);
        assert_eq!(state.relay_settings.choice(), hub_net::RelayChoice::Default);
        assert!(!data_dir(&state).join("relay-settings.json").exists());

        std::fs::write(
            &path,
            br#"{"version":1,"value":{"choice":"custom","urls":["https://Relay.Example.org"]}}"#,
        )
        .unwrap();
        let done = import_settings(&state, source.path(), &data_dir(&state))
            .await
            .unwrap();
        assert_eq!(done.read, 1);
        assert_ne!(state.relay_settings.choice(), hub_net::RelayChoice::Default);
        assert!(data_dir(&state).join("relay-settings.json").is_file());
    }

    #[tokio::test]
    async fn a_salvaged_mailbox_choice_goes_through_the_settings_setter() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let source = tempfile::tempdir().unwrap();
        write_settings_file(
            &source.path().join("mailbox-settings.json"),
            &super::super::mailbox_settings::MailboxSetting::Operator,
        )
        .unwrap();

        let done = import_settings(&state, source.path(), &data_dir(&state))
            .await
            .unwrap();

        assert_eq!(done.read, 1);
        assert_eq!(done.outcome, SalvageOutcome::Imported);
        assert_eq!(done.note_code, None);
        assert!(
            data_dir(&state)
                .join("mailbox-trusted-catalog.json")
                .is_file(),
            "the setter writes the trusted catalogue beside the choice"
        );
    }

    #[tokio::test]
    async fn settings_with_nothing_to_import_finish_skipped() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let source = tempfile::tempdir().unwrap();

        let done = import_settings(&state, source.path(), &data_dir(&state))
            .await
            .unwrap();

        assert_eq!(done.read, 0);
        assert_eq!(done.outcome, SalvageOutcome::Skipped);
        assert_eq!(done.note_code, None);
    }

    fn pin(
        content: u8,
        reason: Option<hub_store::ContentPinReason>,
    ) -> hub_store::ContentPinRecord {
        hub_store::ContentPinRecord {
            revision: 1,
            content_id: hub_core::ids::ContentId::from_bytes([content; 32]),
            hash: hub_core::ids::CiphertextBlobHash::from_bytes([content; 32]),
            ciphertext_bytes: 10,
            references: reason
                .map(|reason| {
                    vec![hub_store::ContentPinReference {
                        owner_id: hub_store::ContentPinOwnerId::from_bytes([1; 16]),
                        reason,
                        created_at_ms: 1,
                        expires_at_ms: None,
                        retain_until_ms: 1,
                    }]
                })
                .unwrap_or_default(),
            retained_until_ms: 0,
            eligible_after_ms: None,
            last_used_at_ms: 0,
        }
    }

    fn custody(
        hash: u8,
        owners: Vec<hub_store::PhysicalBlobOwnerKind>,
    ) -> hub_store::PhysicalBlobCustody {
        hub_store::PhysicalBlobCustody {
            record: hub_store::PhysicalBlobRecord {
                key: hub_store::PhysicalBlobKey::from_bytes([hash; 32]),
                exact_bytes: 100,
                serve_class: None,
                revision: 1,
                retain_until_ms: 0,
                eligible_after_ms: None,
                last_used_at_ms: 0,
            },
            owners,
        }
    }

    #[test]
    fn only_sent_content_and_own_space_uploads_are_salvaged() {
        let sent = outgoing_content_ids(&[
            pin(1, Some(hub_store::ContentPinReason::OutgoingTransfer)),
            pin(2, Some(hub_store::ContentPinReason::ReceivedCopy)),
            pin(3, Some(hub_store::ContentPinReason::User)),
            pin(4, None),
        ]);
        assert_eq!(sent.len(), 1);
        assert!(sent.contains(&hub_core::ids::ContentId::from_bytes([1; 32])));

        let blobs = salvage_blobs(
            vec![
                custody(
                    10,
                    vec![hub_store::PhysicalBlobOwnerKind::Content(
                        hub_core::ids::ContentId::from_bytes([1; 32]),
                    )],
                ),
                custody(
                    11,
                    vec![hub_store::PhysicalBlobOwnerKind::Content(
                        hub_core::ids::ContentId::from_bytes([2; 32]),
                    )],
                ),
                custody(
                    12,
                    vec![hub_store::PhysicalBlobOwnerKind::ScopedAttachment(
                        hub_core::ids::ContentId::from_bytes([3; 32]),
                    )],
                ),
                custody(
                    13,
                    vec![
                        hub_store::PhysicalBlobOwnerKind::ScopedAttachmentCopy(
                            hub_core::ids::ContentId::from_bytes([4; 32]),
                        ),
                        hub_store::PhysicalBlobOwnerKind::ScopedAttachmentMirror(
                            hub_core::ids::ContentId::from_bytes([5; 32]),
                        ),
                    ],
                ),
            ],
            &sent,
        );
        assert_eq!(blobs.len(), 2);
        assert_eq!(
            blobs[&[10; 32]].content,
            Some(hub_core::ids::ContentId::from_bytes([1; 32]))
        );
        assert_eq!(
            blobs[&[12; 32]].scoped,
            Some(hub_core::ids::ContentId::from_bytes([3; 32]))
        );
        assert!(blobs[&[12; 32]].content.is_none());
    }

    #[test]
    fn a_partial_blob_copy_is_replaced_and_a_complete_one_is_kept() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("content-blobs");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("blob"), b"ciphertext").unwrap();
        let destination = directory.path().join("work").join("old-blobs");
        let partial = destination.with_file_name("old-blobs.partial");
        fs::create_dir_all(&partial).unwrap();
        fs::write(partial.join("half"), b"half").unwrap();

        copy_tree_atomic(&source, &destination).unwrap();

        assert_eq!(fs::read(destination.join("blob")).unwrap(), b"ciphertext");
        assert!(!partial.exists());
        fs::write(destination.join("kept"), b"later").unwrap();
        copy_tree_atomic(&source, &destination).unwrap();
        assert_eq!(fs::read(destination.join("kept")).unwrap(), b"later");
    }

    #[test]
    fn copy_space_is_refused_below_the_source_size_plus_headroom() {
        assert!(!has_copy_space(100, 100));
        assert!(!has_copy_space(COPY_HEADROOM_BYTES, 1));
        assert!(has_copy_space(COPY_HEADROOM_BYTES + 100, 100));
    }

    #[test]
    fn a_link_in_an_old_folder_is_removed_without_following_it() {
        let directory = tempfile::tempdir().unwrap();
        let old = directory.path().join("data.moved-20260101-000000");
        fs::create_dir_all(old.join("vault")).unwrap();
        fs::write(old.join("vault").join("a.vault"), b"key").unwrap();
        fs::write(old.join("hub.redb"), b"db").unwrap();
        destroy_keys_literal(&old).unwrap();
        assert!(!old.join("vault").exists());
        assert!(old.join("hub.redb").is_file());
        delete_tree_no_links(&old).unwrap();
        assert!(!old.exists());
    }
}
