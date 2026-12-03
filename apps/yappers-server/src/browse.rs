//! `yappers-server storage browse`: a keyboard-only terminal browser over one bot's local
//! storage. It reads the same snapshot `storage ls` prints and sends the same
//! [`StorageAction`]s `storage prune|unshare|gc` send, so every rule (last-copy protection,
//! oldest first, unshare grants nothing) stays in the one storage core.
//!
//! [`Browser`] is the pure part: the snapshot as rows, the cursor, the key handling and the
//! confirmation of destructive actions. [`run`] only draws it and forwards its actions.
use crate::control::{Request, StorageAction};
use crate::paths::Paths;
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Modifier, Style},
    widgets::{Block, List, ListState, Paragraph},
};
use serde::Deserialize;
use serde_json::Value;

const DAY_MS: u64 = 86_400_000;
/// What `p` prunes: the CLI's default age.
const PRUNE_AGE_DAYS: u64 = 30;
const HELP: &str = "j/k move  l/Enter files  h chats  u unshare  p prune 30d  c clear cache  \
r reload  q quit";
const CLEAR_ASK: &str =
    "Remove every cache copy this bot can fetch again? Own uploads and last copies stay. y/n";

/// One snapshot as `storage ls` answers it (the app's own JSON shape).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    captured_at_ms: u64,
    total_bytes: u64,
    partial: bool,
    by_scope: Vec<ScopeRow>,
    files: Vec<FileRow>,
    unshared_scopes: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScopeRow {
    key: String,
    name: String,
    files: u64,
    bytes: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileRow {
    key: String,
    scope_key: String,
    kind: String,
    name: String,
    bytes: u64,
    date_ms: u64,
    own_upload: bool,
    last_known_holder: bool,
    unshared: bool,
}

/// One chat (a Space, a DM, or the device's own files) in the left column.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Chat {
    key: String,
    name: String,
    files: u64,
    bytes: u64,
    unshared: bool,
}

impl Chat {
    /// Only a DM or a Space can stop resharing; the device row is not shared.
    fn shareable(&self) -> bool {
        self.key.starts_with("dm:") || self.key.starts_with("space:")
    }
}

/// Which column the cursor is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Chats,
    Files,
}

/// What a key asks the terminal loop to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Quit,
    Reload,
    /// Send this to the server, then reload.
    Run(StorageAction),
}

/// Everything [`draw`] puts on screen, already as text.
#[derive(Debug, PartialEq, Eq)]
pub struct View {
    pub header: String,
    pub chats: Vec<String>,
    pub files: Vec<String>,
    pub chat: Option<usize>,
    pub file: Option<usize>,
    pub focus: Pane,
    pub footer: String,
}

/// The browser's state: the last snapshot, the cursor and a pending confirmation.
pub struct Browser {
    bot: String,
    captured_at_ms: u64,
    total_bytes: u64,
    partial: bool,
    chats: Vec<Chat>,
    files: Vec<FileRow>,
    focus: Pane,
    chat: usize,
    file: usize,
    confirm: Option<StorageAction>,
    status: String,
}

impl Browser {
    /// The browser of `bot` over the snapshot text `storage ls` answered.
    pub fn new(bot: &str, snapshot: &str) -> Result<Self, String> {
        let mut browser = Self {
            bot: bot.to_owned(),
            captured_at_ms: 0,
            total_bytes: 0,
            partial: false,
            chats: Vec::new(),
            files: Vec::new(),
            focus: Pane::Chats,
            chat: 0,
            file: 0,
            confirm: None,
            status: String::new(),
        };
        browser.load(snapshot)?;
        Ok(browser)
    }

    /// Replaces the rows with a newer snapshot; the cursor stays on the same chat when it is
    /// still listed.
    pub fn load(&mut self, snapshot: &str) -> Result<(), String> {
        let snapshot: Snapshot = serde_json::from_str(snapshot)
            .map_err(|error| format!("unreadable storage snapshot: {error}"))?;
        let selected = self.chats.get(self.chat).map(|chat| chat.key.clone());
        self.captured_at_ms = snapshot.captured_at_ms;
        self.total_bytes = snapshot.total_bytes;
        self.partial = snapshot.partial;
        self.chats = snapshot
            .by_scope
            .into_iter()
            .map(|row| Chat {
                unshared: snapshot.unshared_scopes.contains(&row.key),
                key: row.key,
                name: row.name,
                files: row.files,
                bytes: row.bytes,
            })
            .collect();
        self.files = snapshot.files;
        self.chat = selected
            .and_then(|key| self.chats.iter().position(|chat| chat.key == key))
            .unwrap_or(0);
        self.file = self.file.min(self.chat_files().len().saturating_sub(1));
        if self.chat_files().is_empty() {
            self.focus = Pane::Chats;
        }
        Ok(())
    }

    /// The files of the chat under the cursor, in the core's order.
    fn chat_files(&self) -> Vec<&FileRow> {
        let Some(chat) = self.chats.get(self.chat) else {
            return Vec::new();
        };
        self.files
            .iter()
            .filter(|file| file.scope_key == chat.key)
            .collect()
    }

    /// Handles one key press; `Some` when the terminal loop has work.
    pub fn key(&mut self, code: KeyCode) -> Option<Step> {
        if let Some(action) = self.confirm.take() {
            if matches!(code, KeyCode::Char('y' | 'Y')) {
                self.status = "Working...".into();
                return Some(Step::Run(action));
            }
            self.status = "Cancelled.".into();
            return None;
        }
        self.status.clear();
        match code {
            KeyCode::Char('q') | KeyCode::Esc => return Some(Step::Quit),
            KeyCode::Char('r') => return Some(Step::Reload),
            KeyCode::Down | KeyCode::Char('j') => self.step(1),
            KeyCode::Up | KeyCode::Char('k') => self.step(-1),
            KeyCode::Home => self.step(isize::MIN),
            KeyCode::End => self.step(isize::MAX),
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Enter => {
                if !self.chat_files().is_empty() {
                    self.focus = Pane::Files;
                }
            }
            KeyCode::Left | KeyCode::Char('h') => self.focus = Pane::Chats,
            KeyCode::Tab => {
                self.focus = match self.focus {
                    Pane::Files => Pane::Chats,
                    Pane::Chats if !self.chat_files().is_empty() => Pane::Files,
                    Pane::Chats => Pane::Chats,
                }
            }
            KeyCode::Char('u') => return self.unshare(),
            KeyCode::Char('p') => self.ask_prune(),
            KeyCode::Char('c') => {
                self.status = CLEAR_ASK.into();
                self.confirm = Some(StorageAction::Gc);
            }
            _ => {}
        }
        None
    }

    /// Moves the cursor of the focused column by `delta`, clamped to its rows.
    fn step(&mut self, delta: isize) {
        let (cursor, rows) = match self.focus {
            Pane::Chats => (self.chat, self.chats.len()),
            Pane::Files => (self.file, self.chat_files().len()),
        };
        let moved = cursor
            .saturating_add_signed(delta)
            .min(rows.saturating_sub(1));
        match self.focus {
            Pane::Chats => {
                if moved != self.chat {
                    self.chat = moved;
                    self.file = 0;
                }
            }
            Pane::Files => self.file = moved,
        }
    }

    /// Stops (or resumes) resharing the file or chat under the cursor; reversible, so no
    /// confirmation.
    fn unshare(&mut self) -> Option<Step> {
        match self.focus {
            Pane::Files => {
                let file = self.chat_files().get(self.file).copied()?.clone();
                Some(Step::Run(StorageAction::Unshare {
                    file: Some(file.key),
                    chat: None,
                    unshared: !file.unshared,
                }))
            }
            Pane::Chats => {
                let chat = self.chats.get(self.chat)?;
                if !chat.shareable() {
                    self.status = "This device's own files are not shared.".into();
                    return None;
                }
                Some(Step::Run(StorageAction::Unshare {
                    file: None,
                    chat: Some(chat.key.clone()),
                    unshared: !chat.unshared,
                }))
            }
        }
    }

    /// Asks before pruning the chat under the cursor.
    fn ask_prune(&mut self) {
        let Some(chat) = self.chats.get(self.chat) else {
            return;
        };
        self.status = format!(
            "Remove local copies in {} unused for {PRUNE_AGE_DAYS} days? Last copies stay. y/n",
            chat.name
        );
        self.confirm = Some(StorageAction::Prune {
            older_than_ms: PRUNE_AGE_DAYS * DAY_MS,
            target_bytes: None,
            scope: Some(chat.key.clone()),
            kind: None,
            dry_run: false,
        });
    }

    /// Records how `action` went, as the server answered it.
    pub fn finish(&mut self, action: &StorageAction, answer: Result<String, String>) {
        self.status = match answer {
            Err(error) => format!("Failed: {error}"),
            Ok(text) => {
                let answer: Value = serde_json::from_str(&text).unwrap_or_default();
                match action {
                    StorageAction::Prune { .. } | StorageAction::Gc => {
                        let count = |field: &str| answer[field].as_u64().unwrap_or(0);
                        let mut line = format!(
                            "Removed {} files ({}).",
                            count("removed"),
                            size(count("freedBytes"))
                        );
                        if count("failed") > 0 {
                            line.push_str(&format!(" {} could not be removed.", count("failed")));
                        }
                        line
                    }
                    StorageAction::Unshare { unshared: true, .. } => "Stopped resharing.".into(),
                    StorageAction::Unshare {
                        unshared: false, ..
                    } => "Resharing again.".into(),
                    StorageAction::Du | StorageAction::Ls { .. } => String::new(),
                }
            }
        };
    }

    /// Shows `message` in the footer (a failed reload).
    pub fn note(&mut self, message: String) {
        self.status = message;
    }

    /// The screen as text.
    pub fn view(&self) -> View {
        let files = self.chat_files();
        View {
            header: format!(
                "{}: {} on this device{}",
                self.bot,
                size(self.total_bytes),
                if self.partial {
                    " (at least; too many files to count)"
                } else {
                    ""
                }
            ),
            chats: self.chats.iter().map(chat_line).collect(),
            files: files
                .iter()
                .map(|file| file_line(file, self.captured_at_ms))
                .collect(),
            chat: (!self.chats.is_empty()).then_some(self.chat),
            file: (self.focus == Pane::Files && !files.is_empty()).then_some(self.file),
            focus: self.focus,
            footer: if self.status.is_empty() {
                HELP.to_owned()
            } else {
                self.status.clone()
            },
        }
    }
}

fn chat_line(chat: &Chat) -> String {
    format!(
        "{:>10}  {} ({} files){}",
        size(chat.bytes),
        chat.name,
        chat.files,
        if chat.unshared { "  [unshared]" } else { "" }
    )
}

fn file_line(file: &FileRow, now_ms: u64) -> String {
    let days = now_ms.saturating_sub(file.date_ms) / DAY_MS;
    let mut line = format!(
        "{:>10}  {:>4}  {:<14}  {}",
        size(file.bytes),
        if days == 0 {
            "today".to_owned()
        } else {
            format!("{days}d")
        },
        file.kind,
        file.name
    );
    if file.own_upload {
        line.push_str("  [yours]");
    }
    if file.last_known_holder {
        line.push_str("  [last copy]");
    }
    if file.unshared {
        line.push_str("  [unshared]");
    }
    line
}

/// `bytes` in binary units, one decimal from KiB on.
fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

fn draw(frame: &mut Frame<'_>, view: &View) {
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(35), Constraint::Percentage(65)]).areas(body);
    frame.render_widget(Paragraph::new(view.header.as_str()), header);
    frame.render_stateful_widget(
        column("Chats", &view.chats, view.focus == Pane::Chats),
        left,
        &mut ListState::default().with_selected(view.chat),
    );
    frame.render_stateful_widget(
        column("Files", &view.files, view.focus == Pane::Files),
        right,
        &mut ListState::default().with_selected(view.file),
    );
    frame.render_widget(Paragraph::new(view.footer.as_str()), footer);
}

fn column<'a>(title: &'static str, rows: &'a [String], focused: bool) -> List<'a> {
    let border = if focused {
        Style::new().add_modifier(Modifier::BOLD)
    } else {
        Style::new().add_modifier(Modifier::DIM)
    };
    List::new(rows.iter().map(String::as_str))
        .block(Block::bordered().title(title).border_style(border))
        .highlight_style(Style::new().add_modifier(Modifier::REVERSED))
}

async fn snapshot(paths: &Paths, bot: &str) -> Result<String, String> {
    super::forward(
        paths,
        Request::Storage {
            bot: bot.to_owned(),
            storage: StorageAction::Ls { kind: None },
        },
    )
    .await
}

/// Runs the browser of `bot` until `q`. The first snapshot is read before the terminal is
/// taken over, so a missing bot is reported as any other command's error.
pub async fn run(paths: &Paths, bot: String) -> Result<String, String> {
    let mut browser = Browser::new(&bot, &snapshot(paths, &bot).await?)?;
    let mut terminal = ratatui::try_init().map_err(|error| error.to_string())?;
    let result = drive(paths, &bot, &mut browser, &mut terminal).await;
    ratatui::restore();
    result.map(|()| String::new())
}

async fn drive(
    paths: &Paths,
    bot: &str,
    browser: &mut Browser,
    terminal: &mut ratatui::DefaultTerminal,
) -> Result<(), String> {
    loop {
        let view = browser.view();
        terminal
            .draw(|frame| draw(frame, &view))
            .map_err(|error| error.to_string())?;
        let event = tokio::task::spawn_blocking(crossterm::event::read)
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        // Windows also reports releases; only a press counts.
        let Event::Key(key) = event else { continue };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return Ok(());
        }
        let reload = match browser.key(key.code) {
            None => false,
            Some(Step::Quit) => return Ok(()),
            Some(Step::Reload) => true,
            Some(Step::Run(action)) => {
                let answer = super::forward(
                    paths,
                    Request::Storage {
                        bot: bot.to_owned(),
                        storage: action.clone(),
                    },
                )
                .await;
                browser.finish(&action, answer);
                true
            }
        };
        if reload {
            let loaded = match snapshot(paths, bot).await {
                Ok(text) => browser.load(&text),
                Err(error) => Err(error),
            };
            if let Err(error) = loaded {
                browser.note(format!("Reload failed: {error}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: u64 = 1_800_000_000_000;

    fn snapshot_text() -> String {
        json!({
            "capturedAtMs": NOW,
            "totalBytes": 3 * 1024 * 1024,
            "partial": false,
            "byScope": [
                {"key": "space:aa", "name": "Book Club", "files": 2, "bytes": 3 * 1024 * 1024},
                {"key": "device", "name": "This device", "files": 0, "bytes": 0},
            ],
            "byKind": [],
            "files": [
                {
                    "key": "space:aa:1", "scopeKey": "space:aa", "kind": "attachments",
                    "chat": "Book Club", "name": "map.png", "mediaType": "image/png",
                    "bytes": 2 * 1024 * 1024, "dateMs": NOW - 3 * DAY_MS, "ownUpload": false,
                    "lastKnownHolder": false, "unshared": false, "removable": true,
                    "canDelete": true, "needsConfirmation": false,
                },
                {
                    "key": "space:aa:2", "scopeKey": "space:aa", "kind": "attachments",
                    "chat": "Book Club", "name": "notes.pdf", "mediaType": "application/pdf",
                    "bytes": 1024 * 1024, "dateMs": NOW, "ownUpload": true,
                    "lastKnownHolder": true, "unshared": true, "removable": true,
                    "canDelete": false, "needsConfirmation": true,
                },
            ],
            "yapps": [],
            "unsharedScopes": ["space:aa"],
        })
        .to_string()
    }

    fn browser() -> Browser {
        Browser::new("dice", &snapshot_text()).unwrap()
    }

    #[test]
    fn the_view_lists_chats_and_the_files_of_the_selected_chat() {
        let view = browser().view();
        assert_eq!(view.header, "dice: 3.0 MiB on this device");
        assert_eq!(
            view.chats,
            [
                "   3.0 MiB  Book Club (2 files)  [unshared]",
                "       0 B  This device (0 files)",
            ]
        );
        assert_eq!(view.chat, Some(0));
        assert_eq!(view.file, None);
        assert_eq!(view.focus, Pane::Chats);
        assert_eq!(view.files.len(), 2);
        assert!(view.files[0].contains("3d") && view.files[0].ends_with("map.png"));
        assert!(
            view.files[1].contains("today")
                && view.files[1].ends_with("notes.pdf  [yours]  [last copy]  [unshared]")
        );
        assert_eq!(view.footer, HELP);
    }

    #[test]
    fn keys_move_between_the_columns_and_rows() {
        let mut browser = browser();
        assert_eq!(browser.key(KeyCode::Char('l')), None);
        assert_eq!(browser.view().focus, Pane::Files);
        assert_eq!(browser.view().file, Some(0));
        browser.key(KeyCode::Char('j'));
        browser.key(KeyCode::Down);
        assert_eq!(browser.view().file, Some(1), "clamped at the last row");
        browser.key(KeyCode::Char('h'));
        browser.key(KeyCode::Char('j'));
        let view = browser.view();
        assert_eq!((view.chat, view.files.len()), (Some(1), 0));
        // A chat without files keeps the cursor in the chat column.
        browser.key(KeyCode::Enter);
        assert_eq!(browser.view().focus, Pane::Chats);
        assert_eq!(browser.key(KeyCode::Char('q')), Some(Step::Quit));
        assert_eq!(browser.key(KeyCode::Char('r')), Some(Step::Reload));
    }

    #[test]
    fn unshare_toggles_the_row_under_the_cursor() {
        let mut browser = browser();
        assert_eq!(
            browser.key(KeyCode::Char('u')),
            Some(Step::Run(StorageAction::Unshare {
                file: None,
                chat: Some("space:aa".into()),
                unshared: false,
            }))
        );
        browser.key(KeyCode::Tab);
        assert_eq!(
            browser.key(KeyCode::Char('u')),
            Some(Step::Run(StorageAction::Unshare {
                file: Some("space:aa:1".into()),
                chat: None,
                unshared: true,
            }))
        );
        browser.key(KeyCode::Char('h'));
        browser.key(KeyCode::End);
        assert_eq!(browser.key(KeyCode::Char('u')), None);
        assert_eq!(
            browser.view().footer,
            "This device's own files are not shared."
        );
    }

    #[test]
    fn prune_and_clear_wait_for_a_yes() {
        let mut browser = browser();
        assert_eq!(browser.key(KeyCode::Char('p')), None);
        assert!(
            browser
                .view()
                .footer
                .starts_with("Remove local copies in Book Club")
        );
        assert_eq!(browser.key(KeyCode::Char('n')), None);
        assert_eq!(browser.view().footer, "Cancelled.");
        browser.key(KeyCode::Char('p'));
        assert_eq!(
            browser.key(KeyCode::Char('y')),
            Some(Step::Run(StorageAction::Prune {
                older_than_ms: 30 * DAY_MS,
                target_bytes: None,
                scope: Some("space:aa".into()),
                kind: None,
                dry_run: false,
            }))
        );
        browser.key(KeyCode::Char('c'));
        // Any other key, even one that would act, only cancels.
        assert_eq!(browser.key(KeyCode::Char('q')), None);
        browser.key(KeyCode::Char('c'));
        assert_eq!(
            browser.key(KeyCode::Char('Y')),
            Some(Step::Run(StorageAction::Gc))
        );
    }

    #[test]
    fn results_and_reloads_update_the_footer_and_keep_the_chat() {
        let mut browser = browser();
        browser.finish(
            &StorageAction::Gc,
            Ok(r#"{"removed": 2, "failed": 1, "freedBytes": 2048}"#.into()),
        );
        assert_eq!(
            browser.view().footer,
            "Removed 2 files (2.0 KiB). 1 could not be removed."
        );
        browser.finish(&StorageAction::Gc, Err("no bot dice".into()));
        assert_eq!(browser.view().footer, "Failed: no bot dice");
        browser.key(KeyCode::Char('j'));
        browser.load(&snapshot_text()).unwrap();
        assert_eq!(browser.view().chat, Some(1));
        assert!(browser.load("{}").is_err());
    }

    #[test]
    fn sizes_read_in_binary_units() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1023), "1023 B");
        assert_eq!(size(1536), "1.5 KiB");
        assert_eq!(size(5 * 1024 * 1024 * 1024), "5.0 GiB");
    }
}
