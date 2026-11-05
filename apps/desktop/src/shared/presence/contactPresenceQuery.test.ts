import { describe, expect, it, vi } from "vitest";
import { createContactPresenceQuery, PRESENCE_STALE_AFTER_MS, presenceBindingKey } from "./contactPresenceQuery";
import type { ContactPresenceSnapshot } from "../../bridge/contactPresenceBridge";
const binding = { accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1 };
const snapshot = (): ContactPresenceSnapshot => ({ ...binding, capturedAtMs: 1000, partial: false, refreshAtMs: null, people: [] });
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }
describe("presence reader lifetime", () => {
  it("coalesces reads and retires an old A -> B -> A result without replacing a new response", async () => {
    let identity: string | null = presenceBindingKey(binding); let changed = () => {};
    const old = deferred<ContactPresenceSnapshot>(), fresh = deferred<ContactPresenceSnapshot>();
    const read = vi.fn().mockReturnValueOnce(old.promise).mockReturnValueOnce(fresh.promise);
    const query = createContactPresenceQuery(binding, { read, identity: () => identity, subscribeIdentity(listener) { changed = listener; return () => {}; } });
    query.start(); void query.refresh(); expect(read).toHaveBeenCalledTimes(1);
    identity = null; changed(); identity = presenceBindingKey(binding); changed(); expect(read).toHaveBeenCalledTimes(2);
    const current = { ...snapshot(), capturedAtMs: 2000 }; fresh.resolve(current); await Promise.resolve(); await Promise.resolve();
    old.resolve(snapshot()); await Promise.resolve(); await Promise.resolve();
    expect(query.getSnapshot().snapshot).toBe(current); query.stop();
  });
  it("cleanup or unavailable reader cannot publish an already pending visible result", async () => {
    const pending = deferred<ContactPresenceSnapshot>();
    const query = createContactPresenceQuery(binding, { read: () => pending.promise, identity: () => presenceBindingKey(binding), subscribeIdentity: () => () => {} });
    query.start(); query.stop(); pending.resolve({ ...snapshot(), people: [{ accountId: "c".repeat(64), state: "online", hidden: false, lastSeenMs: null }] });
    await Promise.resolve(); await Promise.resolve(); expect(query.getSnapshot().snapshot).toBeNull();
  });
  it("keeps the last good reading through one failed poll and marks it stale only after the window", async () => {
    let clock = 0;
    const read = vi.fn().mockResolvedValueOnce(snapshot()).mockRejectedValue(new Error("offline"));
    const query = createContactPresenceQuery(binding, { read, identity: () => presenceBindingKey(binding), subscribeIdentity: () => () => {}, now: () => clock });
    query.start(); await Promise.resolve(); await Promise.resolve();
    const good = query.getSnapshot();
    expect(good).toEqual({ snapshot: snapshot(), stale: false });
    clock = 5_000; await query.refresh();
    expect(query.getSnapshot()).toBe(good);
    clock = PRESENCE_STALE_AFTER_MS; await query.refresh();
    expect(query.getSnapshot()).toEqual({ snapshot: good.snapshot, stale: true });
    read.mockResolvedValueOnce(snapshot()); await query.refresh();
    expect(query.getSnapshot()).toEqual({ snapshot: good.snapshot, stale: false });
    query.stop(); expect(query.getSnapshot()).toEqual({ snapshot: null, stale: false });
  });
  it("publishes nothing for a poll that shows the same people", async () => {
    const online = (capturedAtMs: number): ContactPresenceSnapshot => ({ ...snapshot(), capturedAtMs,
      people: [{ accountId: "c".repeat(64), state: "online", hidden: false, lastSeenMs: null }] });
    const read = vi.fn().mockResolvedValueOnce(online(1000)).mockResolvedValueOnce(online(6000))
      .mockResolvedValueOnce({ ...online(11_000), people: [{ accountId: "c".repeat(64), state: "offline", hidden: false, lastSeenMs: 10_000 }] });
    const query = createContactPresenceQuery(binding, { read, identity: () => presenceBindingKey(binding), subscribeIdentity: () => () => {} });
    const listener = vi.fn(); query.subscribe(listener);
    query.start(); await Promise.resolve(); await Promise.resolve();
    expect(listener).toHaveBeenCalledTimes(1);
    const first = query.getSnapshot();
    await query.refresh(); expect(listener).toHaveBeenCalledTimes(1); expect(query.getSnapshot()).toBe(first);
    await query.refresh(); expect(listener).toHaveBeenCalledTimes(2);
    expect(query.getSnapshot().snapshot?.people[0].state).toBe("offline"); query.stop();
  });
});
