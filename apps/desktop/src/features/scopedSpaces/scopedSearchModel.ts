// Pure view-model helpers for per-channel message search (ADR 0055 plan
// slice S7b2d): raw-query validation and result-list phase resolution. No
// React, no store or bridge imports -- everything here is a plain function
// over already-known inputs, matching `scopedSpaceViewModel.ts`'s own "no
// mocking required" precedent.
//
// `validateScopedSearchQuery` mirrors -- but does not replace -- the
// backend's own authoritative `validate_search_query`
// (`crates/hub-app/src/scoped_room/search.rs`): the raw query must be
// 1..=256 UTF-8 bytes and free of C0/C1 control characters, and an
// all-whitespace query is rejected. The backend checks byte length and
// control characters against the *raw* query it receives and only then
// normalizes it (NFKD, strip combining marks, lowercase, collapse
// whitespace) to catch an all-whitespace query; this client-side check
// instead trims first (the brief's own "a query field (trimmed, ...)" --
// this is also what `scopedSearchMessages` actually sends), then checks
// control characters and byte length against that trimmed text, which is
// simpler and does not require reimplementing NFKD client-side. The one
// resulting difference -- a raw query over 256 bytes that trims down to
// 256 or fewer -- still round-trips to the backend and gets its own
// authoritative `scoped_invalid_input` rejection, already a mapped error
// code, so nothing is silently accepted.

export const SCOPED_SEARCH_QUERY_MAX_BYTES = 256;

export type ScopedSearchQueryRejectionReason = "empty" | "too_long" | "control_characters";

export type ScopedSearchQueryValidation =
  | { ok: true; query: string }
  | { ok: false; reason: ScopedSearchQueryRejectionReason };

/** The same C0/C1 bucket the backend's own `is_disallowed_query_control` rejects (`scoped_room/search.rs`): every character in `\u0000`-`\u001F` and `\u007F`-`\u009F`, checked by Unicode scalar value so an astral character is never miscounted as two disallowed halves. */
function hasDisallowedScopedSearchQueryControlCharacter(value: string): boolean {
  for (const character of value) {
    const codePoint = character.codePointAt(0) ?? 0;
    if ((codePoint >= 0x00 && codePoint <= 0x1f) || (codePoint >= 0x7f && codePoint <= 0x9f)) {
      return true;
    }
  }
  return false;
}

function utf8ByteLength(value: string): number {
  return new TextEncoder().encode(value).length;
}

/** Trims `raw`, then validates it as a `scopedSearchMessages` query. An all-whitespace (or empty) `raw` trims to `""` and is rejected as `"empty"`. Never throws. */
export function validateScopedSearchQuery(raw: string): ScopedSearchQueryValidation {
  const trimmed = raw.trim();
  if (trimmed.length === 0) return { ok: false, reason: "empty" };
  if (hasDisallowedScopedSearchQueryControlCharacter(trimmed)) {
    return { ok: false, reason: "control_characters" };
  }
  if (utf8ByteLength(trimmed) > SCOPED_SEARCH_QUERY_MAX_BYTES) {
    return { ok: false, reason: "too_long" };
  }
  return { ok: true, query: trimmed };
}

export type ScopedSearchStatus = "idle" | "loading" | "loadingMore" | "loadingPrevious" | "ready" | "error";

export type ScopedSearchPhase = "prompt" | "loading" | "error" | "empty" | "ready";

/**
 * Resolves the search panel's own rendering phase, distinct from
 * `scopedSpaceViewModel.ts`'s own `scopedListPhase`: before any query has
 * ever been submitted (`entry === null`) there is no fetch in flight and
 * nothing failed, so this is `"prompt"` rather than that function's own
 * `"loading"` default (which assumes a fetch always starts as soon as a
 * component mounts, true for every other scoped list but not for a search
 * panel that opens empty). A "more results" affordance is driven
 * independently by the entry's own `nextCursor`, the same way the timeline
 * separates its "load older" control from `scopedListPhase`'s own result --
 * including while `"loadingMore"`, which this still reports as `"ready"`
 * so the already-visible result list stays on screen under the in-flight
 * "more" load. A zero-result page with a cursor (`hasMore`) is `"ready"`
 * too, never `"empty"`: only the searched part had no match.
 */
export function scopedSearchPhase(
  entry: {
    status: ScopedSearchStatus;
    errorCode: string | null;
    resultCount: number;
    hasMore: boolean;
  } | null,
): ScopedSearchPhase {
  if (entry === null) return "prompt";
  if (entry.resultCount === 0 && entry.status === "loading") return "loading";
  // A bounded page can come back empty with a cursor to older messages:
  // that is not the end, so More stays reachable (and a failed More keeps
  // its cursor for the retry instead of restarting the search).
  if (entry.hasMore) return "ready";
  if (entry.resultCount === 0 && entry.status === "error") return "error";
  if (entry.resultCount === 0) return "empty";
  return "ready";
}

/**
 * Whether focus leaving the channel search field dismisses it (closes and clears the search).
 * Only an untouched search goes: an empty field with no results open, with focus moving neither
 * within the field nor into the results. A typed query or open results stay through a result
 * press, Down into the results, a mobile submit (which blurs the input) and the window losing
 * focus; Escape still clears and closes.
 */
export function scopedSearchFieldDismissesOnBlur(state: {
  open: boolean;
  value: string;
  resultsOpen: boolean;
  focusInField: boolean;
  focusInResults: boolean;
}): boolean {
  if (!state.open || state.focusInField || state.focusInResults) return false;
  return state.value.length === 0 && !state.resultsOpen;
}
