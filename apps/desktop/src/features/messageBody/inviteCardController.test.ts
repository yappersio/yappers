import { describe, expect, it, vi } from "vitest";

import type { ScopedJoinPreview } from "../../bridge/linkPreviewBridge";

import {
  createInviteCardController,
  inviteEffect,
  type InviteAnswer,
} from "./inviteCardController";

const LINK = `yapinvite1:${"A".repeat(24)}`;
const SPACE = "s".repeat(64);

const preview = (
  status: ScopedJoinPreview["status"],
  spaceId: string | null = SPACE,
): ScopedJoinPreview => ({
  status,
  spaceId,
  linkKind: spaceId === null ? null : "invite",
  linkText: spaceId === null ? null : LINK,
  hintedName: null,
  details: null,
});

/** A promise the test settles when it chooses. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
}

function setup(cached: ScopedJoinPreview | null = null) {
  const loads: {
    fresh: boolean;
    userAsked: boolean;
    pending: ReturnType<typeof deferred<ScopedJoinPreview>>;
  }[] = [];
  const previews = {
    peek: vi.fn(() => cached),
    load: vi.fn((_link: string, fresh = false, userAsked = false) => {
      const pending = deferred<ScopedJoinPreview>();
      loads.push({ fresh, userAsked, pending });
      return pending.promise;
    }),
  };
  const openSpace = vi.fn();
  const prefillJoin = vi.fn();
  const controller = createInviteCardController({ link: LINK, previews, openSpace, prefillJoin });
  return { controller, previews, loads, openSpace, prefillJoin };
}

const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("what a press does once a fresh look has answered", () => {
  const cases: [InviteAnswer, "join" | "open" | "retry" | "load", string][] = [
    [preview("open"), "join", "prefillJoin"],
    [preview("open"), "open", "stay"],
    [preview("open"), "retry", "stay"],
    [preview("open"), "load", "stay"],
    [preview("needsClick"), "load", "stay"],
    [preview("alreadyMember"), "load", "stay"],
    [preview("alreadyMember"), "join", "openSpace"],
    [preview("alreadyMember"), "open", "openSpace"],
    [preview("alreadyMember"), "retry", "stay"],
    [preview("expired"), "join", "stay"],
    [preview("revoked"), "join", "stay"],
    [preview("notForYou"), "join", "stay"],
    [preview("invalid", null), "join", "stay"],
    [preview("unreachable"), "retry", "stay"],
    ["failed", "join", "stay"],
    ["failed", "retry", "stay"],
  ];
  it.each(cases)("%j with %s -> %s", (answer, action, kind) => {
    expect(inviteEffect(action, answer).kind).toBe(kind);
  });

  it("opens the Space the answer names", () => {
    expect(inviteEffect("open", preview("alreadyMember"))).toEqual({
      kind: "openSpace",
      spaceId: SPACE,
    });
    expect(inviteEffect("open", preview("alreadyMember", null)).kind).toBe("stay");
  });
});

describe("a card that is about to be seen", () => {
  it("asks once and shows the answer", async () => {
    const { controller, previews, loads } = setup();
    expect(controller.store.getState()).toEqual({ answer: null, busy: false });
    controller.watch();
    loads[0]!.pending.resolve(preview("open"));
    await flush();
    expect(previews.load).toHaveBeenCalledTimes(1);
    expect(controller.store.getState().answer).toMatchObject({ status: "open" });
  });

  it("starts from the answer the cache still holds", () => {
    const { controller } = setup(preview("expired"));
    expect(controller.store.getState().answer).toMatchObject({ status: "expired" });
  });

  it("says the look failed when the lookup itself is refused", async () => {
    const { controller, loads } = setup();
    controller.watch();
    loads[0]!.pending.reject({ code: "account_not_ready" });
    await flush();
    expect(controller.store.getState().answer).toBe("failed");
  });

  it("drops an answer that arrives after the card left the screen", async () => {
    const { controller, loads } = setup();
    const stop = controller.watch();
    stop();
    loads[0]!.pending.resolve(preview("open"));
    await flush();
    expect(controller.store.getState().answer).toBeNull();
  });

  it("takes the answer of the newest watching when the card came back", async () => {
    const { controller, loads } = setup();
    const first = controller.watch();
    first();
    controller.watch();
    loads[0]!.pending.resolve(preview("expired"));
    loads[1]!.pending.resolve(preview("open"));
    await flush();
    // The older watching's answer is dropped; the newer one's stands.
    expect(controller.store.getState().answer).toMatchObject({ status: "open" });
  });
});

describe("pressing the button", () => {
  async function pressed(
    action: "join" | "open" | "retry" | "load",
    fresh: ScopedJoinPreview | "reject",
    cached = preview("open"),
  ) {
    const world = setup(cached);
    world.controller.watch();
    const press = world.controller.press(action);
    const look = world.loads.at(-1)!;
    expect(look.fresh).toBe(true);
    if (fresh === "reject") look.pending.reject({ code: "scoped_network_unavailable" });
    else look.pending.resolve(fresh);
    await press;
    return world;
  }

  it("looks afresh first, then opens the join screen for a link that still stands", async () => {
    const { prefillJoin, openSpace, controller } = await pressed("join", preview("open"));
    expect(prefillJoin).toHaveBeenCalledTimes(1);
    expect(openSpace).not.toHaveBeenCalled();
    expect(controller.store.getState()).toMatchObject({ busy: false, answer: { status: "open" } });
  });

  it("opens the Space instead of joining when the reader joined meanwhile, here or elsewhere", async () => {
    const { prefillJoin, openSpace } = await pressed("join", preview("alreadyMember"));
    expect(openSpace).toHaveBeenCalledWith(SPACE);
    expect(prefillJoin).not.toHaveBeenCalled();
  });

  it("shows the new state and goes nowhere when the invitation ran out or was withdrawn", async () => {
    for (const status of ["expired", "revoked", "notForYou"] as const) {
      const { prefillJoin, openSpace, controller } = await pressed("join", preview(status));
      expect(prefillJoin).not.toHaveBeenCalled();
      expect(openSpace).not.toHaveBeenCalled();
      expect(controller.store.getState().answer).toMatchObject({ status });
    }
  });

  it("joins nothing by itself when Open finds the invitation still standing", async () => {
    const world = await pressed("open", preview("open"), preview("alreadyMember"));
    const { prefillJoin, openSpace, controller } = world;
    expect(openSpace).not.toHaveBeenCalled();
    expect(prefillJoin).not.toHaveBeenCalled();
    expect(controller.store.getState().answer).toMatchObject({ status: "open" });
  });

  it("only looks again for Try again", async () => {
    const world = await pressed("retry", preview("alreadyMember"), preview("unreachable"));
    const { prefillJoin, openSpace, controller } = world;
    expect(openSpace).not.toHaveBeenCalled();
    expect(prefillJoin).not.toHaveBeenCalled();
    expect(controller.store.getState().answer).toMatchObject({ status: "alreadyMember" });
  });

  it("Load preview looks afresh, shows what it found, and joins or opens nothing", async () => {
    const standing = await pressed("load", preview("open"), preview("needsClick"));
    expect(standing.loads.at(-1)?.userAsked).toBe(true);
    expect(standing.prefillJoin).not.toHaveBeenCalled();
    expect(standing.openSpace).not.toHaveBeenCalled();
    expect(standing.controller.store.getState()).toMatchObject({ busy: false, answer: { status: "open" } });

    const member = await pressed("load", preview("alreadyMember"), preview("needsClick"));
    expect(member.openSpace).not.toHaveBeenCalled();
    expect(member.controller.store.getState().answer).toMatchObject({ status: "alreadyMember" });
  });

  it("goes nowhere when the look fails, and says the card could not check", async () => {
    const { prefillJoin, openSpace, controller } = await pressed("join", "reject");
    expect(prefillJoin).not.toHaveBeenCalled();
    expect(openSpace).not.toHaveBeenCalled();
    expect(controller.store.getState()).toMatchObject({ answer: "failed", busy: false });
  });

  it("is busy while the look is under way, and ignores a second press then", async () => {
    const { controller, loads, previews, prefillJoin } = setup(preview("open"));
    controller.watch();
    const first = controller.press("join");
    expect(controller.store.getState().busy).toBe(true);
    const second = controller.press("join");
    await second;
    expect(previews.load).toHaveBeenCalledTimes(2);
    loads[1]!.pending.resolve(preview("open"));
    await first;
    expect(prefillJoin).toHaveBeenCalledTimes(1);
    expect(controller.store.getState().busy).toBe(false);
  });

  it("acts on nothing when the card left the screen while the look was under way", async () => {
    const { controller, loads, prefillJoin, openSpace } = setup(preview("open"));
    const stop = controller.watch();
    const press = controller.press("join");
    stop();
    loads[1]!.pending.resolve(preview("alreadyMember"));
    await press;
    expect(prefillJoin).not.toHaveBeenCalled();
    expect(openSpace).not.toHaveBeenCalled();
    expect(controller.store.getState().busy).toBe(false);
  });

  it("cannot be pressed before the card is on screen", async () => {
    const { controller, previews } = setup(preview("open"));
    await controller.press("join");
    expect(previews.load).not.toHaveBeenCalled();
  });

  it("an earlier watch cannot replace the fresh verdict from a press", async () => {
    const { controller, loads } = setup(preview("open"));
    controller.watch();
    const press = controller.press("join");
    loads[1]!.pending.resolve(preview("revoked")); await press;
    loads[0]!.pending.resolve(preview("open")); await Promise.resolve();
    expect(controller.store.getState().answer).toMatchObject({ status: "revoked" });
  });

  it("checks session ownership before acting on an answer", async () => {
    let current = true;
    let resolve!: (value: ScopedJoinPreview) => void;
    const openSpace = vi.fn(), prefillJoin = vi.fn();
    const controller = createInviteCardController({ link: LINK,
      previews: { peek: () => preview("open"), load: () => new Promise((done) => { resolve = done; }) },
      current: () => current, openSpace, prefillJoin });
    controller.watch(); const press = controller.press("join");
    current = false; resolve(preview("alreadyMember")); await press;
    expect(openSpace).not.toHaveBeenCalled(); expect(prefillJoin).not.toHaveBeenCalled();
  });
});
