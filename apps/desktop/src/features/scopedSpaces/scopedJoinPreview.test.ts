import { afterEach, describe, expect, it, vi } from "vitest";
import type { ScopedJoinPreview } from "../../bridge/linkPreviewBridge";
import { createScopedJoinPreview, JOIN_PREVIEW_DEBOUNCE_MS, joinPreviewInput, joinPreviewShowsHistory, type JoinPreviewState } from "./scopedJoinPreview";

const answer = (name: string): ScopedJoinPreview => ({ status: "open", spaceId: "a".repeat(64),
  linkKind: "join", linkText: "yapjoin1:AAAA", hintedName: null,
  details: { spaceName: name, memberCount: 7, onlineCount: null, inviterName: "Ada",
    admission: "approval", expiresAtMs: null, historyPolicy: "all" } });
function setup(input = "7K2P9-QXMAB") {
  vi.useFakeTimers(); let owned = true;
  const pending: Array<{ resolve(value: ScopedJoinPreview): void; reject(error: unknown): void }> = [];
  const load = vi.fn(() => new Promise<ScopedJoinPreview>((resolve, reject) => pending.push({ resolve, reject })));
  const controller = createScopedJoinPreview({ current: () => owned, cache: { load, peek: () => null } }, input);
  controller.start();
  return { controller, load, pending, invalidate: () => { owned = false; } };
}
afterEach(() => vi.useRealTimers());

describe("the join history line", () => {
  const ready = (preview: ScopedJoinPreview): JoinPreviewState =>
    ({ input: "x", phase: "ready", answer: preview });

  it("offers a window for an open Space unless it holds joiners from their grant", () => {
    expect(joinPreviewShowsHistory(ready(answer("Book club")))).toBe(true);
    const details = answer("Book club").details!;
    expect(joinPreviewShowsHistory(ready({
      ...answer("Book club"),
      details: { ...details, historyPolicy: "fromGrant" },
    }))).toBe(false);
    expect(joinPreviewShowsHistory(ready({
      ...answer("Book club"),
      details: { ...details, admission: "invite_only" },
    }))).toBe(false);
    expect(joinPreviewShowsHistory({ input: "x", phase: "loading", answer: null })).toBe(false);
  });
});

describe("join dialog preview ownership", () => {
  it("does not fetch incomplete or empty codes; groups a complete code", () => {
    for (const text of ["", "7K2P", "abc"]) expect(joinPreviewInput(text)).toBeNull();
    expect(joinPreviewInput("7k2p9qxmab")).toBe("7K2P9-QXMAB");
    expect(joinPreviewInput("yapjoin1:AAAA")).toBe("yapjoin1:AAAA");
    const link = `yapjoin1:${"A".repeat(40)}`;
    expect(joinPreviewInput(`yappers://spaces/join?link=${encodeURIComponent(link)}`)).toBe(link);
    expect(joinPreviewInput("x".repeat(16_385))).toBeNull();
  });
  it("never loads on its own while the automatic look is off", async () => {
    const { controller, load } = setup("");
    controller.setInput("7K2P"); await vi.advanceTimersByTimeAsync(1_000);
    controller.setInput("7k2p9qxmab"); await vi.advanceTimersByTimeAsync(1_000);
    expect(load).not.toHaveBeenCalled();
    expect(controller.getSnapshot()).toMatchObject({ phase: "idle", answer: null });
    controller.stop();
  });
  it("looks by itself once a whole code rests: debounced, fresh and never user-asked", async () => {
    const { controller, load, pending } = setup("");
    controller.setAuto(true);
    controller.setInput("7k2p9qxma"); await vi.advanceTimersByTimeAsync(100);
    controller.setInput("7k2p9qxmab"); await vi.advanceTimersByTimeAsync(JOIN_PREVIEW_DEBOUNCE_MS - 1);
    expect(load).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(load).toHaveBeenCalledExactlyOnceWith("7K2P9-QXMAB", true, false);
    pending[0]!.resolve(answer("Book club")); await Promise.resolve(); await Promise.resolve();
    expect(controller.getSnapshot()).toMatchObject({ phase: "ready" });
    controller.stop();
  });
  it("looks at a deep-linked code on start, and not at an incomplete one", async () => {
    vi.useFakeTimers();
    const load = vi.fn(() => new Promise<ScopedJoinPreview>(() => undefined));
    const mk = (input: string) => {
      const c = createScopedJoinPreview({ current: () => true, cache: { load, peek: () => null } }, input);
      c.setAuto(true); c.start(); return c;
    };
    const partial = mk("7K2P"); await vi.advanceTimersByTimeAsync(1_000);
    expect(load).not.toHaveBeenCalled();
    const whole = mk("7K2P9-QXMAB"); await vi.advanceTimersByTimeAsync(JOIN_PREVIEW_DEBOUNCE_MS);
    expect(load).toHaveBeenCalledExactlyOnceWith("7K2P9-QXMAB", true, false);
    partial.stop(); whole.stop();
  });
  it("switching the automatic look off cancels one that is waiting", async () => {
    const { controller, load } = setup();
    controller.setAuto(true); await vi.advanceTimersByTimeAsync(JOIN_PREVIEW_DEBOUNCE_MS - 10);
    controller.setAuto(false); await vi.advanceTimersByTimeAsync(1_000);
    expect(load).not.toHaveBeenCalled();
    controller.stop();
  });
  it("loads only when asked, fresh and as user-asked", async () => {
    const { controller, load, pending } = setup();
    void controller.refresh();
    expect(load).toHaveBeenCalledExactlyOnceWith("7K2P9-QXMAB", true, true);
    expect(controller.getSnapshot().phase).toBe("loading");
    pending[0]!.resolve(answer("Book club")); await Promise.resolve(); await Promise.resolve();
    expect(controller.getSnapshot()).toMatchObject({ phase: "ready", answer: { details: { spaceName: "Book club" } } });
    controller.stop();
  });
  it("does not ask for an incomplete code even when asked", async () => {
    const { controller, load } = setup("7K2P");
    await controller.refresh();
    expect(load).not.toHaveBeenCalled();
    controller.stop();
  });
  it("keeps the refusal's code: previews off reads as previews off", async () => {
    const { controller, pending } = setup();
    void controller.refresh();
    pending[0]!.reject({ code: "link_previews_off" }); await Promise.resolve(); await Promise.resolve();
    expect(controller.getSnapshot()).toMatchObject({ phase: "failed", errorCode: "link_previews_off" });
    controller.stop();
  });
  it.each(["success", "failure"])("clears input immediately and ignores the old %s", async (result) => {
    const { controller, pending } = setup(); void controller.refresh();
    controller.setInput("ABCDE-FGHJK"); expect(controller.getSnapshot()).toMatchObject({ phase: "idle", answer: null });
    void controller.refresh();
    pending[1]!.resolve(answer("New Space")); await Promise.resolve();
    if (result === "success") pending[0]!.resolve(answer("Old Space"));
    else pending[0]!.reject(new Error("old failure"));
    await Promise.resolve(); await Promise.resolve();
    expect(controller.getSnapshot()).toMatchObject({ phase: "ready", answer: { details: { spaceName: "New Space" } } });
    controller.stop();
  });
  it("retries a failure and only lets the latest refresh land", async () => {
    const { controller, pending } = setup(); void controller.refresh();
    pending[0]!.reject(new Error("offline")); await Promise.resolve(); await Promise.resolve();
    expect(controller.getSnapshot().phase).toBe("failed");
    const old = controller.refresh(), latest = controller.refresh();
    pending[2]!.resolve(answer("Latest")); await latest;
    pending[1]!.resolve(answer("Old")); await old;
    expect(controller.getSnapshot().answer?.details?.spaceName).toBe("Latest");
    controller.stop();
  });
  it.each(["close", "session"])("drops late response and submit effects after %s", async (kind) => {
    const world = setup(); void world.controller.refresh();
    const submitCurrent = world.controller.capture();
    expect(submitCurrent()).toBe(true);
    if (kind === "close") world.controller.stop(); else world.invalidate();
    world.pending[0]!.resolve(answer("Secret")); await Promise.resolve();
    expect(submitCurrent()).toBe(false);
    expect(world.controller.getSnapshot().answer).toBeNull();
    world.controller.stop();
  });
  it("an earlier opening cannot clear or finish the new opening", async () => {
    const world = setup(); void world.controller.refresh();
    const old = world.controller.capture(); world.controller.stop(); world.controller.start();
    void world.controller.refresh();
    world.pending[0]!.reject(new Error("old")); await Promise.resolve();
    expect(old()).toBe(false); expect(world.controller.getSnapshot().phase).toBe("loading");
    world.pending[1]!.resolve(answer("Reopened")); await Promise.resolve();
    expect(world.controller.getSnapshot().answer?.details?.spaceName).toBe("Reopened");
    world.controller.stop();
  });
});
