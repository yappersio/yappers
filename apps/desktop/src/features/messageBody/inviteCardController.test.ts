import { describe, expect, it, vi } from "vitest";

import type { ScopedJoinPreview } from "../../bridge/linkPreviewBridge";

import {
  createInviteCardController,
  inviteEffect,
  joinEffect,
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
    fromFriend: string | null;
    pending: ReturnType<typeof deferred<ScopedJoinPreview>>;
  }[] = [];
  const previews = {
    peek: vi.fn(() => cached),
    load: vi.fn((_link: string, fresh = false, userAsked = false, fromFriend: string | null = null) => {
      const pending = deferred<ScopedJoinPreview>();
      loads.push({ fresh, userAsked, fromFriend, pending });
      return pending.promise;
    }),
  };
  const openSpace = vi.fn();
  const prefillJoin = vi.fn();
  const controller = createInviteCardController({ link: LINK, previews, openSpace, prefillJoin });
  return { controller, previews, loads, openSpace, prefillJoin };
}

describe("what a look press does once a fresh look has answered", () => {
  const cases: [InviteAnswer, "open" | "retry" | "load", string][] = [
    [preview("open"), "open", "stay"],
    [preview("open"), "retry", "stay"],
    [preview("open"), "load", "stay"],
    [preview("needsClick"), "load", "stay"],
    [preview("alreadyMember"), "load", "stay"],
    [preview("alreadyMember"), "open", "openSpace"],
    [preview("alreadyMember"), "retry", "stay"],
    [preview("unreachable"), "retry", "stay"],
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

describe("what Join does with the answer in hand", () => {
  it("opens the join screen with no answer, a failed look, or any answer but membership", () => {
    for (const answer of [null, "failed", preview("open"), preview("unreachable"), preview("needsClick"),
      preview("expired")] as const) {
      expect(joinEffect(answer).kind).toBe("prefillJoin");
    }
  });
  it("opens a Space the reader is known to be in", () => {
    expect(joinEffect(preview("alreadyMember"))).toEqual({ kind: "openSpace", spaceId: SPACE });
  });
});

describe("a card that is on screen", () => {
  it("never asks for a preview merely because the row is shown", () => {
    const { controller, previews, loads } = setup();
    expect(controller.store.getState()).toEqual({ answer: null, busy: false });
    controller.watch();
    expect(loads).toHaveLength(0);
    expect(previews.load).not.toHaveBeenCalled();
  });

  it("starts from the answer the cache still holds", () => {
    const { controller } = setup(preview("expired"));
    expect(controller.store.getState().answer).toMatchObject({ status: "expired" });
  });

  it("drops an answer that arrives after the card left the screen", async () => {
    const { controller, loads } = setup();
    const stop = controller.watch();
    const press = controller.press("load");
    stop();
    loads[0]!.pending.resolve(preview("open"));
    await press;
    expect(controller.store.getState().answer).toBeNull();
  });
});

describe("pressing Join", () => {
  it("opens the join screen at once, with no preview and no look", async () => {
    const { controller, previews, prefillJoin, openSpace } = setup();
    controller.watch();
    await controller.press("join");
    expect(previews.load).not.toHaveBeenCalled();
    expect(prefillJoin).toHaveBeenCalledTimes(1);
    expect(openSpace).not.toHaveBeenCalled();
  });

  it("does not wait for a look under way", async () => {
    const { controller, previews, prefillJoin } = setup();
    controller.watch();
    void controller.press("load");
    expect(controller.store.getState().busy).toBe(true);
    await controller.press("join");
    expect(prefillJoin).toHaveBeenCalledTimes(1);
    expect(previews.load).toHaveBeenCalledTimes(1);
  });

  it("opens the Space when the answer in hand says the reader is in it", async () => {
    const { controller, prefillJoin, openSpace } = setup(preview("alreadyMember"));
    controller.watch();
    await controller.press("join");
    expect(openSpace).toHaveBeenCalledWith(SPACE);
    expect(prefillJoin).not.toHaveBeenCalled();
  });

  it("cannot be pressed before the card is on screen, or for another session", async () => {
    const { controller, prefillJoin } = setup();
    await controller.press("join");
    expect(prefillJoin).not.toHaveBeenCalled();
    const other = vi.fn();
    const ended = createInviteCardController({ link: LINK, previews: { peek: () => null, load: vi.fn() },
      current: () => false, openSpace: vi.fn(), prefillJoin: other });
    ended.watch();
    await ended.press("join");
    expect(other).not.toHaveBeenCalled();
  });
});

describe("an automatic look", () => {
  it("is never user-asked, shows what it finds, and acts on nothing", async () => {
    const world = setup();
    world.controller.watch();
    const look = world.controller.autoLoad("f".repeat(64));
    expect(world.loads).toHaveLength(1);
    expect(world.loads[0]!.fresh).toBe(true);
    expect(world.loads[0]!.userAsked).toBe(false);
    expect(world.loads[0]!.fromFriend).toBe("f".repeat(64));
    world.loads[0]!.pending.resolve(preview("alreadyMember"));
    await look;
    expect(world.controller.store.getState().answer).toMatchObject({ status: "alreadyMember" });
    expect(world.openSpace).not.toHaveBeenCalled();
    expect(world.prefillJoin).not.toHaveBeenCalled();
  });

  it("leaves needsClick on show, and Load preview then looks as the reader asking", async () => {
    const world = setup();
    world.controller.watch();
    const auto = world.controller.autoLoad("f".repeat(64));
    world.loads[0]!.pending.resolve(preview("needsClick"));
    await auto;
    expect(world.controller.store.getState().answer).toMatchObject({ status: "needsClick" });
    const press = world.controller.press("load");
    expect(world.loads[1]!.userAsked).toBe(true);
    expect(world.loads[1]!.fromFriend).toBeNull();
    world.loads[1]!.pending.resolve(preview("open"));
    await press;
    expect(world.controller.store.getState().answer).toMatchObject({ status: "open" });
  });
});

describe("pressing a look button", () => {
  async function pressed(
    action: "open" | "retry" | "load",
    fresh: ScopedJoinPreview | "reject",
    cached = preview("open"),
  ) {
    const world = setup(cached);
    world.controller.watch();
    const press = world.controller.press(action);
    const look = world.loads.at(-1)!;
    expect(look.fresh).toBe(true);
    expect(look.userAsked).toBe(true);
    if (fresh === "reject") look.pending.reject({ code: "scoped_network_unavailable" });
    else look.pending.resolve(fresh);
    await press;
    return world;
  }

  it("joins nothing by itself when Open finds the invitation still standing", async () => {
    const world = await pressed("open", preview("open"), preview("alreadyMember"));
    expect(world.openSpace).not.toHaveBeenCalled();
    expect(world.prefillJoin).not.toHaveBeenCalled();
    expect(world.controller.store.getState().answer).toMatchObject({ status: "open" });
  });

  it("Open looks afresh and opens the Space the reader is in", async () => {
    const world = await pressed("open", preview("alreadyMember"), preview("alreadyMember"));
    expect(world.openSpace).toHaveBeenCalledWith(SPACE);
  });

  it("only looks again for Try again", async () => {
    const world = await pressed("retry", preview("alreadyMember"), preview("unreachable"));
    expect(world.openSpace).not.toHaveBeenCalled();
    expect(world.prefillJoin).not.toHaveBeenCalled();
    expect(world.controller.store.getState().answer).toMatchObject({ status: "alreadyMember" });
  });

  it("Load preview looks afresh, shows what it found, and joins or opens nothing", async () => {
    const standing = await pressed("load", preview("open"), preview("needsClick"));
    expect(standing.prefillJoin).not.toHaveBeenCalled();
    expect(standing.openSpace).not.toHaveBeenCalled();
    expect(standing.controller.store.getState()).toMatchObject({ busy: false, answer: { status: "open" } });
  });

  it("says the card could not check when the look fails", async () => {
    const { prefillJoin, openSpace, controller } = await pressed("load", "reject");
    expect(prefillJoin).not.toHaveBeenCalled();
    expect(openSpace).not.toHaveBeenCalled();
    expect(controller.store.getState()).toMatchObject({ answer: "failed", busy: false });
  });

  it("is busy while the look is under way, and ignores a second look press then", async () => {
    const { controller, loads, previews } = setup();
    controller.watch();
    const first = controller.press("load");
    expect(controller.store.getState().busy).toBe(true);
    await controller.press("retry");
    expect(previews.load).toHaveBeenCalledTimes(1);
    loads[0]!.pending.resolve(preview("open"));
    await first;
    expect(controller.store.getState().busy).toBe(false);
  });

  it("acts on nothing when the card left the screen while the look was under way", async () => {
    const { controller, loads, prefillJoin, openSpace } = setup(preview("open"));
    const stop = controller.watch();
    const press = controller.press("open");
    stop();
    loads[0]!.pending.resolve(preview("alreadyMember"));
    await press;
    expect(prefillJoin).not.toHaveBeenCalled();
    expect(openSpace).not.toHaveBeenCalled();
    expect(controller.store.getState().busy).toBe(false);
  });

  it("checks session ownership before acting on an answer", async () => {
    let current = true;
    let resolve!: (value: ScopedJoinPreview) => void;
    const openSpace = vi.fn(), prefillJoin = vi.fn();
    const controller = createInviteCardController({ link: LINK,
      previews: { peek: () => preview("open"), load: () => new Promise((done) => { resolve = done; }) },
      current: () => current, openSpace, prefillJoin });
    controller.watch(); const press = controller.press("open");
    current = false; resolve(preview("alreadyMember")); await press;
    expect(openSpace).not.toHaveBeenCalled(); expect(prefillJoin).not.toHaveBeenCalled();
  });
});
