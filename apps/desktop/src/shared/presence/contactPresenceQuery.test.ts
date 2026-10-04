import { describe, expect, it, vi } from "vitest";
import { createContactPresenceQuery, presenceBindingKey } from "./contactPresenceQuery";
import type { ContactPresenceSnapshot } from "../../bridge/contactPresenceBridge";
const binding = { accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1 };
const snapshot = (): ContactPresenceSnapshot => ({ ...binding, capturedAtMs: 1000, partial: false, people: [] });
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
  it("a failed read clears an old visible claim instead of preserving stale status", async () => {
    const read = vi.fn().mockResolvedValueOnce(snapshot()).mockRejectedValueOnce(new Error("offline"));
    const query = createContactPresenceQuery(binding, { read, identity: () => presenceBindingKey(binding), subscribeIdentity: () => () => {} });
    query.start(); await Promise.resolve(); await Promise.resolve(); expect(query.getSnapshot().snapshot).not.toBeNull();
    await query.refresh(); expect(query.getSnapshot().snapshot).toBeNull(); query.stop();
  });
});
