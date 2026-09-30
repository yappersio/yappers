// The word filter editor's behaviour (test round 1, T34b), as a small store the view follows: the
// reducer's state (`wordFilterEditorModel.ts`) plus reading the Space's filter, following its changes
// and saving the draft. A read is coalesced with any read already out; a change event during a save of
// our own is ignored (the save re-reads when it ends); a save that stops filtering words asks first
// through the shared confirm; an answer for a Space the editor has left is dropped. Everything it
// touches comes in through `WordFilterEditorDeps`, so the tests run it on fakes.

import type { ScopedWordFilter, ScopedWordFilterRule } from "../../bridge/scopedWordFilterBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmRequest, ConfirmResult } from "../../shared/ui/overlay/confirmQueue";

import type { SaveWordFilterResult } from "./scopedWordFilterActions";
import {
  editorCanSave,
  editorReducer,
  INITIAL_EDITOR,
  ruleOf,
  type EditorAction,
  type EditorState,
} from "./wordFilterEditorModel";
import { removedByRule } from "./wordFilterModel";

export interface WordFilterEditorDeps {
  /** The Space's filter, as it stands. */
  load(): Promise<ScopedWordFilter>;
  save(rule: ScopedWordFilterRule): Promise<SaveWordFilterResult>;
  confirm<R>(request: ConfirmRequest<R>): Promise<ConfirmResult<R>>;
  text(): MessageCatalog["wordFilter"]["section"];
}

export interface WordFilterEditor {
  getState(): EditorState;
  subscribe(listener: () => void): () => void;
  /** Applies an edit to the draft (or any other reducer action). */
  dispatch(action: EditorAction): void;
  /** Reads the filter; `silent` is a re-read behind the editor, which never shows a failure. */
  read(silent: boolean): Promise<void>;
  /** Back to reading, for the retry after a first read that failed. */
  restart(): Promise<void>;
  /** The Space said something changed: read again, unless a save of ours is under way. */
  changed(): void;
  save(): Promise<void>;
  start(): Promise<void>;
  stop(): void;
}

export function createWordFilterEditor(deps: WordFilterEditorDeps): WordFilterEditor {
  let state = INITIAL_EDITOR;
  let disposed = false;
  let reading = false;
  let readAgain = false;
  let saving = false;
  const listeners = new Set<() => void>();

  function dispatch(action: EditorAction) {
    if (disposed) return;
    state = editorReducer(state, action);
    for (const listener of [...listeners]) listener();
  }

  async function read(silent: boolean): Promise<void> {
    if (disposed) return;
    if (reading) {
      readAgain = true;
      return;
    }
    reading = true;
    try {
      const filter = await deps.load();
      dispatch({ type: silent ? "refreshed" : "loaded", filter });
    } catch (error) {
      if (!silent) dispatch({ type: "failed", errorCode: commandErrorCode(error) });
    } finally {
      reading = false;
      if (readAgain && !disposed) {
        readAgain = false;
        void read(true);
      }
    }
  }

  async function save(): Promise<void> {
    const current = state;
    if (saving || !editorCanSave(current) || current.draft === null || current.saved === null) return;
    const draft = current.draft;
    const text = deps.text();
    saving = true;
    let saved = false;
    try {
      const removed = removedByRule(ruleOf(current.saved), draft);
      if (removed.words > 0 || removed.lists > 0) {
        const answer = await deps.confirm({
          title: text.saveConfirmTitle,
          description: text.saveConfirmDetail(removed.words, removed.lists),
          confirmLabel: text.saveConfirmAction,
          tone: "danger",
          target: {
            key: "word-filter",
            isCurrent: () => !disposed,
            invalidatedMessage: text.saveChanged,
          },
        });
        if (answer.status !== "confirmed") return;
      }
      dispatch({ type: "saving" });
      const result = await deps.save(draft);
      if (disposed) return;
      if (!result.ok) {
        dispatch({ type: "saveFailed", errorCode: result.errorCode });
        return;
      }
      dispatch({ type: "saved", changed: result.changed });
      saved = true;
    } finally {
      saving = false;
    }
    // The Space's own answer replaces what was saved; a change event that landed first found it clean.
    if (saved) void read(true);
  }

  return {
    getState: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    dispatch,
    read,
    restart() {
      dispatch({ type: "reset" });
      return read(false);
    },
    changed() {
      if (!saving) void read(true);
    },
    save,
    start() {
      disposed = false;
      return read(false);
    },
    stop() {
      disposed = true;
      reading = false;
      readAgain = false;
      saving = false;
    },
  };
}
