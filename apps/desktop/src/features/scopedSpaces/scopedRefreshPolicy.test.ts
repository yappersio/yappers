import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { createScopedRefreshPolicy, SCOPED_REFRESH_DELAY_MS, scopedRefreshVisible } from "./scopedRefreshPolicy";
import type { ScopedQueryEntry, ScopedSpaceListEntry } from "./scopedSpaceQueryStore";

const KEY = "spaceList";

function list(status: ScopedSpaceListEntry["status"], generation = 1): ScopedSpaceListEntry {
  return { kind: "spaceList", status, spaces: [], syncing: [], requestGeneration: generation, errorCode: null };
}

function harness(initial: ScopedQueryEntry | undefined = list("ready")) {
  const entries = new Map<string, ScopedQueryEntry>();
  if (initial !== undefined) entries.set(KEY, initial);
  const reveal = vi.fn((key: string, entry: ScopedQueryEntry) => entries.set(key, entry));
  const policy = createScopedRefreshPolicy((key) => entries.get(key), reveal);
  const write = (entry: ScopedQueryEntry, key = KEY) => entries.set(key, policy.prepare(key, entry));
  return { entries, reveal, policy, write };
}

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe("scoped background refresh policy", () => {
  it("keeps a fast refresh quiet while its generation changes immediately", () => {
    const h = harness();
    h.write(list("refreshing", 2));
    expect(h.entries.get(KEY)).toMatchObject({ status: "refreshing", refreshVisible: false, requestGeneration: 2 });
    expect(scopedRefreshVisible(h.entries.get(KEY))).toBe(false);
    vi.advanceTimersByTime(100);
    h.write(list("ready", 2));
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS);
    expect(h.reveal).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("shows refreshing only when the same read reaches one second", () => {
    const h = harness();
    h.write(list("refreshing", 2));
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS - 1);
    expect(scopedRefreshVisible(h.entries.get(KEY))).toBe(false);
    vi.advanceTimersByTime(1);
    expect(h.entries.get(KEY)).toMatchObject({ status: "refreshing", refreshVisible: true, requestGeneration: 2 });
    expect(h.reveal).toHaveBeenCalledTimes(1);
    h.write(list("ready", 2));
    expect(h.entries.get(KEY)?.status).toBe("ready");
  });

  it("keeps cached empty results quiet instead of showing a first-load skeleton", () => {
    const h = harness();
    h.write(list("loading", 2));
    expect(h.entries.get(KEY)).toMatchObject({ status: "refreshing", refreshVisible: false, spaces: [], requestGeneration: 2 });
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS);
    expect(scopedRefreshVisible(h.entries.get(KEY))).toBe(true);
  });

  it("preserves a first load's loading state without a refresh timer", () => {
    const h = harness();
    h.entries.clear();
    h.write(list("loading"));
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS * 2);
    expect(h.entries.get(KEY)?.status).toBe("loading");
    expect(h.reveal).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("preserves an in-flight older page when a newest-page marker arrives", () => {
    const h = harness({
      kind: "messages", spaceId: "space", channelId: "channel", status: "loadingMore",
      messages: [], nextCursor: "older", requestGeneration: 1, errorCode: null,
    });
    h.write({ ...h.entries.get(KEY)!, status: "refreshing" });
    expect(h.entries.get(KEY)?.status).toBe("loadingMore");
    expect(vi.getTimerCount()).toBe(0);
  });

  it("replaces a superseded timer and never reveals an earlier generation", () => {
    const h = harness();
    h.write(list("refreshing", 2));
    vi.advanceTimersByTime(800);
    h.write(list("refreshing", 3));
    expect(vi.getTimerCount()).toBe(1);
    vi.advanceTimersByTime(200);
    expect(h.reveal).not.toHaveBeenCalled();
    expect(scopedRefreshVisible(h.entries.get(KEY))).toBe(false);
    vi.advanceTimersByTime(800);
    expect(h.entries.get(KEY)).toMatchObject({ status: "refreshing", refreshVisible: true, requestGeneration: 3 });
  });

  it("does not resurrect a removed or evicted entry even before explicit cancellation", () => {
    const h = harness();
    h.write(list("refreshing", 2));
    h.entries.delete(KEY);
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS);
    expect(h.reveal).not.toHaveBeenCalled();
    expect(h.entries.has(KEY)).toBe(false);
  });

  it("does not apply an old account's timer to its replacement list", () => {
    const h = harness();
    h.write(list("refreshing", 2));
    const replacement = list("ready", 3);
    h.entries.clear();
    h.entries.set(KEY, replacement);
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS);
    expect(h.entries.get(KEY)).toBe(replacement);
    expect(h.reveal).not.toHaveBeenCalled();
  });

  it("shows a refresh failure immediately and cancels the pending indicator", () => {
    const h = harness();
    h.write(list("refreshing", 2));
    h.write({ ...list("error", 2), errorCode: "scoped_network_unavailable" });
    expect(h.entries.get(KEY)).toMatchObject({ status: "error", errorCode: "scoped_network_unavailable" });
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS);
    expect(h.reveal).not.toHaveBeenCalled();
  });

  it("cancels timers individually on removal and together on account reset", () => {
    const h = harness();
    h.entries.set("channels:space", list("ready"));
    h.write(list("refreshing", 2));
    h.write(list("refreshing", 3), "channels:space");
    expect(vi.getTimerCount()).toBe(2);
    h.policy.cancel(KEY);
    expect(vi.getTimerCount()).toBe(1);
    h.policy.clear();
    expect(vi.getTimerCount()).toBe(0);
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS);
    expect(h.reveal).not.toHaveBeenCalled();
  });

  it("keeps canonical pending semantics separate from the visible indicator", () => {
    const h = harness();
    h.write(list("loading", 2));
    expect(h.entries.get(KEY)?.status).toBe("refreshing");
    expect(scopedRefreshVisible(h.entries.get(KEY))).toBe(false);
    expect(scopedRefreshVisible(list("refreshing"))).toBe(true);
    expect(scopedRefreshVisible(list("loading"))).toBe(false);
    expect(scopedRefreshVisible(list("ready"))).toBe(false);
    expect(scopedRefreshVisible(list("error"))).toBe(false);
    expect(scopedRefreshVisible(null)).toBe(false);
  });
});
