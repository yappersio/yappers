// What the word filter editor holds and how it changes (test round 1, T34b), as a reducer the view
// renders and the tests walk: the filter as the backend has it (`saved`), the rule being edited
// (`draft`), the add field with the words the last add left out, and the outcome of the last save.
// A silent re-read (the Space's own invalidation) replaces a clean draft at once; a draft with
// changes is kept and the editor says another moderator saved meanwhile.

import type {
  ScopedWordFilter,
  ScopedWordFilterAction,
  ScopedWordFilterList,
  ScopedWordFilterRule,
} from "../../bridge/scopedWordFilterBridge";
import { SCOPED_WORD_FILTER_MAX_HOLD_DAYS } from "../../bridge/scopedWordFilterBridge";

import {
  addEntries,
  holdDaysValid,
  parseEntryLabels,
  removeEntry,
  sameRule,
  withPreset,
  type EntryFailure,
} from "./wordFilterModel";

/** How the last save ended, as the editor says it. */
export type SaveOutcome =
  | { kind: "saved" }
  | { kind: "unchanged" }
  | { kind: "failed"; errorCode: string };

export interface EditorState {
  phase: "loading" | "ready" | "error";
  errorCode: string | null;
  /** The filter as the backend has it; `null` until it is read. */
  saved: ScopedWordFilter | null;
  /** The rule being edited. */
  draft: ScopedWordFilterRule | null;
  /** The add field's text. */
  input: string;
  /** What the words added next do. */
  action: ScopedWordFilterAction;
  /** The words the last add left out, with why. */
  failures: EntryFailure[];
  /** How many words the last add took. */
  lastAdded: number;
  /** A moderator saved a change while this draft had changes of its own. */
  changedElsewhere: boolean;
  saving: boolean;
  outcome: SaveOutcome | null;
}

export type EditorAction =
  /** Back to reading: another Space, or the retry button. */
  | { type: "reset" }
  | { type: "loaded"; filter: ScopedWordFilter }
  | { type: "failed"; errorCode: string }
  | { type: "refreshed"; filter: ScopedWordFilter }
  | { type: "input"; text: string }
  | { type: "chooseAction"; action: ScopedWordFilterAction }
  | { type: "add" }
  | { type: "remove"; index: number }
  | { type: "preset"; list: ScopedWordFilterList; action: ScopedWordFilterAction | null }
  | { type: "holdDays"; days: number }
  | { type: "revert" }
  | { type: "saving" }
  | { type: "saved"; changed: boolean }
  | { type: "saveFailed"; errorCode: string };

export const INITIAL_EDITOR: EditorState = {
  phase: "loading",
  errorCode: null,
  saved: null,
  draft: null,
  input: "",
  action: "hold",
  failures: [],
  lastAdded: 0,
  changedElsewhere: false,
  saving: false,
  outcome: null,
};

/** The rule a filter states (the permission it was read with is not part of it). */
export function ruleOf(filter: ScopedWordFilter): ScopedWordFilterRule {
  return { entries: filter.entries, presets: filter.presets, holdDays: filter.holdDays };
}

/** Whether the draft differs from what the Space has saved. */
export function editorDirty(state: EditorState): boolean {
  return state.saved !== null && state.draft !== null && !sameRule(state.draft, ruleOf(state.saved));
}

/** Whether the draft can be saved now: it changes something, all of it valid, and no save is out. */
export function editorCanSave(state: EditorState): boolean {
  const { draft } = state;
  return editorDirty(state) && !state.saving && draft !== null && holdDaysValid(draft.holdDays);
}

function adopt(state: EditorState, filter: ScopedWordFilter): EditorState {
  return {
    ...state,
    phase: "ready",
    errorCode: null,
    saved: filter,
    draft: ruleOf(filter),
    changedElsewhere: false,
  };
}

export function editorReducer(state: EditorState, action: EditorAction): EditorState {
  switch (action.type) {
    case "reset":
      return INITIAL_EDITOR;
    case "loaded":
      return { ...adopt(state, action.filter), saving: false };
    case "failed":
      // A filter already read stays on screen; only a first read that failed is an error.
      return state.saved === null ? { ...state, phase: "error", errorCode: action.errorCode } : state;
    case "refreshed": {
      if (state.saved === null || state.draft === null) return adopt(state, action.filter);
      if (sameRule(ruleOf(state.saved), ruleOf(action.filter))) {
        return { ...state, saved: action.filter };
      }
      if (!editorDirty(state)) return adopt(state, action.filter);
      return { ...state, saved: action.filter, changedElsewhere: true };
    }
    case "input":
      return { ...state, input: action.text, failures: [], lastAdded: 0, outcome: null };
    case "chooseAction":
      return { ...state, action: action.action };
    case "add": {
      if (state.draft === null) return state;
      const labels = parseEntryLabels(state.input);
      if (labels.length === 0) {
        return { ...state, failures: [{ label: "", problem: "empty" }], lastAdded: 0 };
      }
      const outcome = addEntries(state.draft, labels, state.action);
      return {
        ...state,
        draft: outcome.rule,
        // What could not be added stays in the field, to be fixed.
        input: outcome.failures.map((failure) => failure.label).join(", "),
        failures: outcome.failures,
        lastAdded: outcome.added,
        outcome: null,
      };
    }
    case "remove":
      return state.draft === null
        ? state
        : { ...state, draft: removeEntry(state.draft, action.index), outcome: null };
    case "preset":
      return state.draft === null
        ? state
        : { ...state, draft: withPreset(state.draft, action.list, action.action), outcome: null };
    case "holdDays": {
      if (state.draft === null || !Number.isFinite(action.days)) return state;
      const days = Math.min(Math.max(Math.round(action.days), 1), SCOPED_WORD_FILTER_MAX_HOLD_DAYS);
      return { ...state, draft: { ...state.draft, holdDays: days }, outcome: null };
    }
    case "revert":
      return state.saved === null
        ? state
        : { ...adopt(state, state.saved), input: "", failures: [], lastAdded: 0, outcome: null };
    case "saving":
      return { ...state, saving: true, outcome: null };
    case "saved":
      return {
        ...state,
        // What was saved is what the Space has now (the re-read confirms it), so a change event
        // that lands first finds a clean draft rather than another moderator's edit.
        saved:
          state.saved === null || state.draft === null
            ? state.saved
            : { ...state.saved, ...state.draft },
        saving: false,
        input: "",
        failures: [],
        lastAdded: 0,
        outcome: { kind: action.changed ? "saved" : "unchanged" },
      };
    case "saveFailed":
      return { ...state, saving: false, outcome: { kind: "failed", errorCode: action.errorCode } };
  }
}
