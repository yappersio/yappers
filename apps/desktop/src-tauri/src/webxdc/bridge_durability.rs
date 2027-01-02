//! Yapps compaction, the bridge side (review 6.1 C). The host asks the open page for
//! `webxdc.yappers.exportState()`; the page posts the JSON text back in pieces
//! (`export-state` bridge messages), which are assembled here, bounded by the carry cap
//! (`APP_CARRY_MAX_BYTES`, 8 MiB), and handed to `webxdc_compact_room`. The output is data: it
//! is never evaluated by the host, only size-checked and hashed. The app cannot start a
//! compaction; only the host UI can.

use std::{
    collections::HashMap,
    sync::{
        Mutex, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use tauri::AppHandle;
use tokio::sync::oneshot;

use crate::{account_host::Active, command_error::CommandError};

/// The characters of the JSON text one piece carries: well under the bridge's message bound
/// even at four UTF-8 bytes a character.
const EXPORT_PIECE_CHARS: usize = 64 * 1024;

/// How long the host waits for the page's export.
const EXPORT_WAIT: Duration = Duration::from_secs(10);

/// Why an export did not arrive whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExportRefusal {
    /// The app assigns no `exportState`, or it threw: it cannot be compacted.
    Unsupported,
    /// The state is over the carry cap.
    TooLarge,
    /// A piece came out of order.
    Broken,
}

struct PendingExport {
    /// The export's own id, which every piece of it names.
    id: u64,
    bytes: Vec<u8>,
    next: u32,
    done: oneshot::Sender<Result<Vec<u8>, ExportRefusal>>,
}

fn exports() -> &'static Mutex<HashMap<String, PendingExport>> {
    static EXPORTS: OnceLock<Mutex<HashMap<String, PendingExport>>> = OnceLock::new();
    EXPORTS.get_or_init(Mutex::default)
}

/// An export's bytes, or why they did not arrive whole.
type ExportAnswer = oneshot::Receiver<Result<Vec<u8>, ExportRefusal>>;

/// Starts waiting for `instance`'s export and names it; a wait already open for the instance is
/// replaced, and a piece of that one settles nothing any more.
pub(crate) fn begin(instance: &str) -> (u64, ExportAnswer) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (done, receiver) = oneshot::channel();
    exports()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(
            instance.to_owned(),
            PendingExport {
                id,
                bytes: Vec::new(),
                next: 0,
                done,
            },
        );
    (id, receiver)
}

/// Drops the pending export `id`, e.g. when the page went away before its state arrived.
fn abandon(instance: &str, id: u64) {
    let mut exports = exports().lock().unwrap_or_else(PoisonError::into_inner);
    if exports.get(instance).is_some_and(|held| held.id == id) {
        exports.remove(instance);
    }
}

/// One `export-state` piece of the export `id` from `instance`'s page. A piece nobody waits for
/// is dropped.
pub(crate) fn piece(instance: &str, id: u64, seq: u32, last: bool, data: &str, missing: bool) {
    let mut exports = exports().lock().unwrap_or_else(PoisonError::into_inner);
    let Some(pending) = exports.get_mut(instance).filter(|held| held.id == id) else {
        return;
    };
    let refusal = if missing {
        Some(ExportRefusal::Unsupported)
    } else if seq != pending.next {
        Some(ExportRefusal::Broken)
    } else if pending.bytes.len() as u64 + data.len() as u64
        > hub_core::webxdc_records::APP_CARRY_MAX_BYTES
    {
        Some(ExportRefusal::TooLarge)
    } else {
        None
    };
    if let Some(refusal) = refusal {
        if let Some(pending) = exports.remove(instance) {
            let _ = pending.done.send(Err(refusal));
        }
        return;
    }
    pending.bytes.extend_from_slice(data.as_bytes());
    pending.next = pending.next.saturating_add(1);
    if last && let Some(pending) = exports.remove(instance) {
        let _ = pending.done.send(Ok(pending.bytes));
    }
}

/// The script the host evaluates in the page: `webxdc.js`'s `__webxdcExportState` calls the
/// app's `webxdc.yappers.exportState`, serializes it as JSON and posts it back in pieces. A page
/// without the hook (no host API) posts one `missing` piece.
pub(crate) fn export_script(id: u64) -> String {
    format!(
        r#"(function () {{
  if (typeof window.__webxdcExportState === "function") {{
    window.__webxdcExportState({piece}, {id});
  }} else if (window.ipc && typeof window.ipc.postMessage === "function") {{
    window.ipc.postMessage(JSON.stringify({{ type: "export-state", id: {id}, seq: 0, last: true, data: "", missing: true }}));
  }}
}})();"#,
        piece = EXPORT_PIECE_CHARS
    )
}

/// Compacts the open app room Yapp `instance`: asks its page for `exportState()`, then
/// publishes that state and pins it as the next epoch's carry. Only an app room's Yapp, open
/// in the pane, can be compacted, and only by an account that may install apps. The state
/// belongs to the pin the open page runs: another pin meanwhile, or another view of the Yapp,
/// refuses the compaction as `webxdc_compact_stale`.
#[tauri::command]
pub(crate) async fn webxdc_compact_room(
    app: AppHandle,
    state: Active,
    instance: String,
) -> Result<String, CommandError> {
    super::validate_instance(&instance)?;
    let account = state
        .event_account_id()
        .ok_or_else(|| CommandError::from_code("webxdc_unavailable"))?;
    let record = state
        .webxdc_instance(account, &instance)
        .map_err(|_| CommandError::from_code("webxdc_unavailable"))?
        .ok_or_else(|| CommandError::from_code("webxdc_instance_missing"))?;
    // The guard cannot read the chat from an instance id: the handler checks the lock itself.
    if state.chat_lock_blocks(crate::state::webxdc::webxdc_lock_target(&record)) {
        return Err(CommandError::from_code("chat_locked"));
    }
    let hub_store::WebxdcPlace::AppRoom {
        room_id,
        channel_id,
        ..
    } = record.place
    else {
        return Err(CommandError::from_code("webxdc_invalid_request"));
    };
    let slot = super::slot_for(Some(&instance))
        .map_err(|_| CommandError::from_code("webxdc_compact_unavailable"))?;
    let Some(view) = slot.runner.open_pin(&instance) else {
        return Err(CommandError::from_code("webxdc_compact_unavailable"));
    };
    let (id, export) = begin(&instance);
    if super::runner::evaluate_in_view(&app, instance.clone(), export_script(id))
        .await
        .is_err()
    {
        abandon(&instance, id);
        return Err(CommandError::from_code("webxdc_compact_unavailable"));
    }
    let exported = match tokio::time::timeout(EXPORT_WAIT, export).await {
        Ok(Ok(Ok(bytes))) => bytes,
        Ok(Ok(Err(ExportRefusal::Unsupported))) => {
            return Err(CommandError::from_code("webxdc_compact_unsupported"));
        }
        Ok(Ok(Err(ExportRefusal::TooLarge))) => {
            return Err(CommandError::from_code("webxdc_compact_too_large"));
        }
        _ => {
            abandon(&instance, id);
            return Err(CommandError::from_code("webxdc_compact_unavailable"));
        }
    };
    if slot.runner.open_pin(&instance) != Some(view) {
        return Err(CommandError::from_code("webxdc_compact_stale"));
    }
    state
        .webxdc_compact_room(
            room_id,
            channel_id,
            crate::state::webxdc_durability::CompactionBasis(view.pin_operation_id),
            exported,
        )
        .await
        .map_err(CommandError::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The export is data bounded by the carry cap: one piece past it refuses the whole export,
    /// and nothing of it is kept.
    #[test]
    fn an_export_over_the_cap_is_refused() {
        let (id, mut receiver) = begin("over-cap");
        let piece_text = "x".repeat(EXPORT_PIECE_CHARS);
        let pieces = hub_core::webxdc_records::APP_CARRY_MAX_BYTES as usize / EXPORT_PIECE_CHARS;
        for seq in 0..=pieces as u32 {
            piece("over-cap", id, seq, false, &piece_text, false);
        }
        assert_eq!(receiver.try_recv().unwrap(), Err(ExportRefusal::TooLarge));
        assert!(!exports().lock().unwrap().contains_key("over-cap"));
    }

    /// A view that went away before the export leaves no pending entry behind.
    #[test]
    fn a_failed_export_is_abandoned() {
        let (id, _receiver) = begin("gone-view");
        assert!(exports().lock().unwrap().contains_key("gone-view"));
        abandon("gone-view", id);
        assert!(!exports().lock().unwrap().contains_key("gone-view"));
    }

    #[test]
    fn pieces_assemble_in_order_and_a_missing_export_is_unsupported() {
        let (id, mut receiver) = begin("whole");
        piece("whole", id, 0, false, "{\"a\":", false);
        piece("whole", id, 1, true, "1}", false);
        assert_eq!(receiver.try_recv().unwrap(), Ok(b"{\"a\":1}".to_vec()));
        let (id, mut receiver) = begin("gap");
        piece("gap", id, 1, true, "x", false);
        assert_eq!(receiver.try_recv().unwrap(), Err(ExportRefusal::Broken));
        let (id, mut receiver) = begin("none");
        piece("none", id, 0, true, "", true);
        assert_eq!(
            receiver.try_recv().unwrap(),
            Err(ExportRefusal::Unsupported)
        );
    }

    /// Two requests for one Yapp never settle each other: a piece of the first one is nobody's
    /// once the second began.
    #[test]
    fn overlapping_exports_keep_their_own_pieces() {
        let (first, mut first_answer) = begin("twice");
        let (second, mut second_answer) = begin("twice");
        piece("twice", first, 0, true, "1", false);
        assert!(first_answer.try_recv().is_err());
        assert!(second_answer.try_recv().is_err());
        abandon("twice", first);
        piece("twice", second, 0, true, "2", false);
        assert_eq!(second_answer.try_recv().unwrap(), Ok(b"2".to_vec()));
    }

    #[test]
    fn the_export_script_posts_export_state_pieces() {
        let script = export_script(7);
        assert!(script.contains("\"export-state\""));
        assert!(script.contains("__webxdcExportState"));
        assert!(script.contains(&EXPORT_PIECE_CHARS.to_string()));
    }
}
