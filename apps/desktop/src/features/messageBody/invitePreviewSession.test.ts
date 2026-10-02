import { describe, expect, it, vi } from "vitest";
import { createInvitePreviewSessions } from "./invitePreviewSession";
import { createInvitePreviewCache } from "./invitePreviewCache";
import type { ScopedJoinPreview } from "../../bridge/linkPreviewBridge";

const answer: ScopedJoinPreview = { status: "alreadyMember", spaceId: "a".repeat(64),
  linkKind: "join", linkText: "hubjoin1:AAAA", hintedName: "Private club", details: null };
function setup() {
  let identity: { key: string; accountId: string } | null = { key: "A:device:1", accountId: "A" };
  let listener = () => {};
  const reads: Array<(answer: ScopedJoinPreview) => void> = [];
  const preview = vi.fn(() => new Promise<ScopedJoinPreview>((resolve) => reads.push(resolve)));
  const sessions = createInvitePreviewSessions({ identity: () => identity,
    subscribe: (callback) => { listener = callback; return () => { listener = () => {}; }; },
    cache: (current) => createInvitePreviewCache({ preview, now: Date.now, current }) });
  return { sessions, reads, preview,
    change(next: typeof identity) { identity = next; listener(); } };
}

describe("invite preview session ownership", () => {
  it("keeps a cache across unrelated updates but never across a coalesced account ABA", async () => {
    const world = setup(); const first = world.sessions.getSnapshot()!;
    const read = first.cache.load("link");
    world.change({ key: "A:device:1", accountId: "A" });
    expect(world.sessions.getSnapshot()).toBe(first);
    world.change({ key: "B:device:1", accountId: "B" });
    world.change({ key: "A:device:1", accountId: "A" });
    const second = world.sessions.getSnapshot()!;
    expect(second.epoch).toBeGreaterThan(first.epoch);
    expect(first.current()).toBe(false);
    world.reads[0]!(answer);
    await expect(read).rejects.toThrow("session ended");
    expect(first.cache.peek("link")).toBeNull();
    expect(second.cache.peek("link")).toBeNull();
    const fresh = second.cache.load("link"); world.reads[1]!(answer);
    await expect(fresh).resolves.toEqual(answer);
    world.sessions.dispose();
  });

  it.each([null, { key: "A:device:2", accountId: "A" }, { key: "A:new-device:1", accountId: "A" }])(
    "invalidates for lock/not-ready or device changes: %j", (next) => {
      const world = setup(); const first = world.sessions.getSnapshot()!;
      world.change(next); world.change({ key: "A:device:1", accountId: "A" });
      expect(first.current()).toBe(false);
      expect(world.sessions.getSnapshot()!.current()).toBe(true);
      world.sessions.dispose();
    });
});
