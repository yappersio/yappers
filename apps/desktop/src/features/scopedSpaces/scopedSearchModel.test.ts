import { describe, expect, it } from "vitest";

import { scopedSearchFieldDismissesOnBlur, scopedSearchPhase, validateScopedSearchQuery } from "./scopedSearchModel";

describe("validateScopedSearchQuery", () => {
  it("rejects an empty query", () => {
    expect(validateScopedSearchQuery("")).toEqual({ ok: false, reason: "empty" });
  });

  it("rejects an all-whitespace query (it trims to empty)", () => {
    expect(validateScopedSearchQuery("   \t\n  ")).toEqual({ ok: false, reason: "empty" });
  });

  it("rejects a query containing a C0 control character", () => {
    expect(validateScopedSearchQuery("hello\u0001world")).toEqual({
      ok: false,
      reason: "control_characters",
    });
  });

  it("rejects a query containing a C1 control character", () => {
    expect(validateScopedSearchQuery("hello\u0090world")).toEqual({
      ok: false,
      reason: "control_characters",
    });
  });

  it("rejects a trimmed query over 256 UTF-8 bytes", () => {
    // 129 copies of "é" (2 UTF-8 bytes each) = 258 bytes.
    expect(validateScopedSearchQuery("é".repeat(129))).toEqual({ ok: false, reason: "too_long" });
  });

  it("accepts a trimmed query at exactly the 256-byte boundary", () => {
    // 128 copies of "é" (2 UTF-8 bytes each) = 256 bytes exactly.
    const query = "é".repeat(128);
    expect(validateScopedSearchQuery(query)).toEqual({ ok: true, query });
  });

  it("accepts a valid query and returns it trimmed", () => {
    expect(validateScopedSearchQuery("  hello world  ")).toEqual({ ok: true, query: "hello world" });
  });

  it("never invokes anything -- pure validation only", () => {
    // No bridge or store dependency exists to spy on; this test documents
    // the contract by asserting the function is synchronous and side-effect
    // free (calling it twice with the same input is idempotent).
    const first = validateScopedSearchQuery("hello");
    const second = validateScopedSearchQuery("hello");
    expect(first).toEqual(second);
  });
});

describe("scopedSearchPhase", () => {
  it("is 'prompt' before any query has been submitted", () => {
    expect(scopedSearchPhase(null)).toBe("prompt");
  });

  it("is 'loading' for the first page of a fresh query", () => {
    expect(scopedSearchPhase({ status: "loading", errorCode: null, resultCount: 0, hasMore: false })).toBe("loading");
  });

  it("is 'error' when a fresh query failed with no prior results", () => {
    expect(scopedSearchPhase({ status: "error", errorCode: "scoped_internal", resultCount: 0, hasMore: false })).toBe(
      "error",
    );
  });

  it("is 'empty' once a search completed with zero results", () => {
    expect(scopedSearchPhase({ status: "ready", errorCode: null, resultCount: 0, hasMore: false })).toBe("empty");
  });

  it("is 'ready' once a search completed with results", () => {
    expect(scopedSearchPhase({ status: "ready", errorCode: null, resultCount: 3, hasMore: true })).toBe("ready");
  });

  it("stays 'ready' while a 'more' page loads on top of existing results", () => {
    expect(scopedSearchPhase({ status: "loadingMore", errorCode: null, resultCount: 3, hasMore: true })).toBe("ready");
  });

  it("is 'ready', not 'empty', when an empty page still has a cursor to older messages", () => {
    expect(scopedSearchPhase({ status: "ready", errorCode: null, resultCount: 0, hasMore: true })).toBe("ready");
    expect(scopedSearchPhase({ status: "loadingMore", errorCode: null, resultCount: 0, hasMore: true })).toBe(
      "ready",
    );
  });

  it("keeps the cursor reachable when More fails after only empty pages", () => {
    expect(scopedSearchPhase({ status: "error", errorCode: "scoped_internal", resultCount: 0, hasMore: true })).toBe(
      "ready",
    );
  });

  it("is 'ready' with no cursor once the results end", () => {
    expect(scopedSearchPhase({ status: "ready", errorCode: null, resultCount: 3, hasMore: false })).toBe("ready");
  });
});

// db42f05c2 dismissed (closed and cleared) the search whenever focus left the field: a result
// could not be clicked, Down into the results closed it, every mobile submit (which blurs the
// input) wiped it and so did alt-tab. Only an empty field with no results open goes on blur.
describe("scopedSearchFieldDismissesOnBlur", () => {
  const base = { open: true, value: "", resultsOpen: false, focusInField: false, focusInResults: false };

  it("dismisses an empty field with no results when focus goes elsewhere", () => {
    expect(scopedSearchFieldDismissesOnBlur(base)).toBe(true);
  });

  it("keeps the search when a result is clicked (focus moves into the results)", () => {
    expect(scopedSearchFieldDismissesOnBlur({ ...base, value: "hello", resultsOpen: true, focusInResults: true })).toBe(false);
    expect(scopedSearchFieldDismissesOnBlur({ ...base, resultsOpen: true, focusInResults: true })).toBe(false);
  });

  it("keeps the search when Down focuses the first result", () => {
    expect(scopedSearchFieldDismissesOnBlur({ ...base, value: "hello", focusInResults: true })).toBe(false);
  });

  it("keeps the results of a mobile submit, which blurs the input", () => {
    expect(scopedSearchFieldDismissesOnBlur({ ...base, value: "hello", resultsOpen: true })).toBe(false);
  });

  it("keeps a typed query when the window loses focus (alt-tab)", () => {
    expect(scopedSearchFieldDismissesOnBlur({ ...base, value: "hello" })).toBe(false);
  });

  it("keeps open results after the field was cleared", () => {
    expect(scopedSearchFieldDismissesOnBlur({ ...base, resultsOpen: true })).toBe(false);
  });

  it("does nothing for a closed field or focus that stays inside it", () => {
    expect(scopedSearchFieldDismissesOnBlur({ ...base, open: false })).toBe(false);
    expect(scopedSearchFieldDismissesOnBlur({ ...base, focusInField: true })).toBe(false);
  });
});
