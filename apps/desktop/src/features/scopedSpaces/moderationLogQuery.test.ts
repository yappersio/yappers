import { describe, expect, it, vi } from "vitest";
import type { ModerationLogPage } from "../../bridge/scopedModerationLogBridge";
import type { AppInvalidatedEvent } from "../../bridge/stateEvents";
import { createModerationLogQuery } from "./moderationLogQuery";
const binding = { accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1, spaceId: "c".repeat(64) };
const page = (at: number, nextCursor: string | null = null): ModerationLogPage => ({ ...binding,
  capturedAtMs: at, rows: [], partial: false, nextCursor });
const settle = async () => { await Promise.resolve(); await Promise.resolve(); };
function setup() {
  let authority: string | null = "A:device:1:Space:ban";
  const subscribers = new Set<() => void>();
  const events: Array<(event: AppInvalidatedEvent) => void> = [];
  const requests: Array<{ cursor: string | null; resolve(page: ModerationLogPage): void; reject(error: unknown): void }> = [];
  const listeners: Array<{ resolve(stop: () => void): void; reject(error: unknown): void }> = [];
  const query = createModerationLogQuery(binding, {
    authority: () => authority,
    subscribeAuthority(listener) { subscribers.add(listener); return () => { subscribers.delete(listener); }; },
    listen: (listener) => { events.push(listener); return new Promise((resolve, reject) => listeners.push({ resolve, reject })); },
    read: (_binding, cursor) => new Promise((resolve, reject) => requests.push({ cursor, resolve, reject })),
  });
  const change = (value: string | null) => { authority = value; for (const listener of subscribers) listener(); };
  const invalidate = (scope: AppInvalidatedEvent["scopes"][number], accountId: string | null = binding.accountId) => {
    events.at(-1)!({ revision: 2, sessionId: 1, full: false, fullCause: null, accountId, scopes: [scope] });
  };
  const start = async () => { query.start(); listeners.at(-1)!.resolve(vi.fn()); await settle(); };
  return { query, requests, listeners, events, subscribers, change, invalidate, start };
}
describe("moderation log query lifetime", () => {
  it("subscribes before the first read and cleans up a listener registered after unmount", async () => {
    const f = setup(); f.query.start(); expect(f.requests).toHaveLength(0);
    f.query.stop(); const stop = vi.fn(); f.listeners[0]!.resolve(stop); await settle();
    expect(stop).toHaveBeenCalledOnce(); expect(f.requests).toHaveLength(0); expect(f.subscribers.size).toBe(0);
  });
  it.each(["success", "error"])("ignores an old %s across permission/account/device/lock ABA", async (kind) => {
    const f = setup(); await f.start(); f.change(null); f.change("A:device:1:Space:ban");
    expect(f.requests).toHaveLength(1);
    if (kind === "success") f.requests[0]!.resolve(page(1)); else f.requests[0]!.reject(new Error("old"));
    await settle(); expect(f.requests).toHaveLength(2);
    expect(f.query.getSnapshot()).toMatchObject({ pending: true, page: null, errorCode: null });
    f.requests[1]!.resolve(page(2)); await settle();
    expect(f.query.getSnapshot().page?.capturedAtMs).toBe(2); f.query.stop();
  });
  it.each(["space", "spaceList", "account"] as const)("clears rows immediately for %s invalidation and never retains them after failure", async (kind) => {
    const f = setup(); await f.start(); f.requests[0]!.resolve(page(1)); await settle();
    const scope = kind === "space" ? { kind, spaceId: binding.spaceId } : { kind };
    f.invalidate(scope); expect(f.query.getSnapshot().page).toBeNull();
    f.requests[1]!.reject(new Error("visibility revoked")); await settle();
    expect(f.query.getSnapshot()).toMatchObject({ phase: "error", page: null, pending: false }); f.query.stop();
  });
  it("guards cursor completion after a refresh and only keeps one bounded page", async () => {
    const f = setup(); await f.start(); f.requests[0]!.resolve(page(1, "opaque")); await settle();
    f.query.next(); f.query.next(); expect(f.requests).toHaveLength(2); expect(f.requests[1]!.cursor).toBe("opaque");
    f.query.refresh(); expect(f.requests).toHaveLength(2);
    f.requests[1]!.resolve(page(2)); await settle(); expect(f.query.getSnapshot().pending).toBe(true);
    expect(f.requests[2]!.cursor).toBeNull();
    f.requests[2]!.resolve(page(3)); await settle(); expect(f.query.getSnapshot().page?.capturedAtMs).toBe(3); f.query.stop();
  });
  it("does not read for an unrelated account/Space invalidation", async () => {
    const f = setup(); await f.start();
    f.invalidate({ kind: "space", spaceId: "d".repeat(64) });
    f.invalidate({ kind: "space", spaceId: binding.spaceId }, "e".repeat(64));
    expect(f.requests).toHaveLength(1); f.query.stop();
  });
  it("does not accept old events or callbacks after stop/start", async () => {
    const f = setup(); await f.start(); const oldEvent = f.events[0]!; f.query.stop(); await f.start();
    oldEvent({ accountId: binding.accountId, sessionId: 1, revision: 3, full: true, fullCause: "lag", scopes: [] });
    expect(f.requests).toHaveLength(1);
    f.requests[0]!.resolve(page(1)); await settle(); expect(f.query.getSnapshot().page).toBeNull();
    f.requests[1]!.resolve(page(2)); await settle(); expect(f.query.getSnapshot().page?.capturedAtMs).toBe(2); f.query.stop();
  });
  it("coalesces a sustained invalidation burst into one in-flight scan and one fresh rerun", async () => {
    const f = setup(); await f.start();
    for (let index = 0; index < 200; index++) f.invalidate({ kind: "space", spaceId: binding.spaceId });
    expect(f.requests).toHaveLength(1);
    f.requests[0]!.resolve(page(1)); await settle();
    expect(f.requests).toHaveLength(2); expect(f.query.getSnapshot().page).toBeNull();
    f.requests[1]!.resolve(page(2)); await settle();
    expect(f.query.getSnapshot()).toMatchObject({ pending: false, page: { capturedAtMs: 2 } });
    expect(f.requests).toHaveLength(2); f.query.stop();
  });
  it("keeps the page a moderator reached when messages arrive, only marking it stale (R2-01)", async () => {
    const f = setup(); await f.start(); f.requests[0]!.resolve(page(1, "opaque")); await settle();
    f.query.next(); f.requests[1]!.resolve(page(2, "later")); await settle();
    for (let index = 0; index < 20; index++) {
      f.invalidate({ kind: "spaceChannel", spaceId: binding.spaceId, channelId: "d".repeat(64) });
    }
    expect(f.requests).toHaveLength(2);
    expect(f.query.getSnapshot()).toMatchObject({ phase: "ready", stale: true, page: { capturedAtMs: 2, nextCursor: "later" } });
    f.query.next(); expect(f.requests[2]!.cursor).toBe("later");
    f.requests[2]!.resolve(page(3)); await settle();
    expect(f.query.getSnapshot()).toMatchObject({ stale: true, page: { capturedAtMs: 3 } });
    f.query.refresh(); expect(f.requests[3]!.cursor).toBeNull();
    f.requests[3]!.resolve(page(4)); await settle();
    expect(f.query.getSnapshot()).toMatchObject({ stale: false, page: { capturedAtMs: 4 } }); f.query.stop();
  });
  it("retries subscription failure without reading unobserved protected data", async () => {
    const f = setup(); f.query.start(); f.listeners[0]!.reject(new Error("listen failed")); await settle();
    expect(f.requests).toHaveLength(0); expect(f.query.getSnapshot().phase).toBe("error");
    f.query.refresh(); f.listeners[1]!.resolve(vi.fn()); await settle(); expect(f.requests).toHaveLength(1); f.query.stop();
  });
  it("rejects a repeated continuation cursor rather than looping over the same page", async () => {
    const f = setup(); await f.start(); f.requests[0]!.resolve(page(1, "same")); await settle();
    f.query.next(); f.requests[1]!.resolve(page(2, "same")); await settle();
    expect(f.query.getSnapshot()).toMatchObject({ phase: "error", page: null }); f.query.stop();
  });
});
