import { describe, expect, it } from "vitest";
import { createCurrentSessions, type SessionIdentity } from "./currentSession";
describe("current UI session lifetime", () => {
  it("a device session can retain identity while a lock change invalidates its old activation", () => {
    let locked = false, change = () => {};
    const source = createCurrentSessions({ identity: () => ({ accountId: "a", localDeviceId: "d", localDeviceGeneration: 1, locked }),
      subscribe(listener) { change = listener; return () => {}; } });
    const first = source.getSnapshot()!; locked = true; change();
    expect(first.current()).toBe(false); expect(source.getSnapshot()?.accountId).toBe("a");
    expect(source.getSnapshot()?.locked).toBe(true); source.dispose();
  });
  it("invalidates coalesced account/device/lock ABA and preserves unrelated updates", () => {
    const initial = { accountId: "a", localDeviceId: "d", localDeviceGeneration: 1 };
    let identity: SessionIdentity | null = initial, changed = () => {};
    const source = createCurrentSessions({ identity: () => identity, subscribe(listener) { changed = listener; return () => {}; } });
    const first = source.getSnapshot()!; changed(); expect(source.getSnapshot()).toBe(first);
    for (const next of [null, { ...initial, accountId: "b" }, { ...initial, localDeviceId: "other" }, { ...initial, localDeviceGeneration: 2 }]) {
      const before = source.getSnapshot()!; identity = next; changed(); identity = initial; changed();
      expect(before.current()).toBe(false); expect(source.getSnapshot()!.current()).toBe(true);
    }
    const last = source.getSnapshot()!; source.dispose(); expect(last.current()).toBe(false);
  });
});
