import { describe, expect, it, vi } from "vitest";

import type { MyYappSession } from "../../bridge/myYappSessionsBridge";
import type { ScopedSendPacing } from "../../bridge/scopedModerationBridge";
import type { WebxdcChannelInstance, WebxdcInstance } from "../../bridge/webxdcBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import {
  BRING_BACK_INTERVAL_MS,
  bringBackComposerKey,
  bringBackReply,
  bringBackTargetOfRunner,
  bringBackTargetOfSession,
  bringBackToChat,
  buildBringBack,
  createBringBackThrottle,
  type BringBackDeps,
  type BringBackTarget,
} from "./yappBringBack";

const ME = "a".repeat(64);
const PEER = "b".repeat(64);

const dmTarget: BringBackTarget = {
  kind: "dm", accountId: ME, peerAccountId: PEER, deliveryId: "d-1", instance: "i-1", name: "Chess",
  authorAccountId: PEER, authorName: "Mira",
};
const channelTarget: BringBackTarget = {
  kind: "channel", accountId: ME, spaceId: "s-1", channelId: "c-1", operationId: "op-1", instance: "i-2",
  name: "Chess", authorAccountId: ME, authorName: "Me",
};

const openPacing: ScopedSendPacing = { slowModeSeconds: 0, newMemberWaitMinutes: 0, exempt: false, wait: null, newcomerUntilMs: null };

function deps(overrides: Partial<BringBackDeps> = {}): BringBackDeps & {
  enqueueDirect: ReturnType<typeof vi.fn>; enqueueChannel: ReturnType<typeof vi.fn>;
} {
  return {
    now: () => 1_000_000,
    throttle: createBringBackThrottle(),
    pacing: async () => openPacing,
    enqueueDirect: vi.fn(),
    enqueueChannel: vi.fn(),
    ...overrides,
  } as never;
}

describe("the bring-back message", () => {
  it("answers a DM Yapp's delivery with the generated text and names the Yapp", () => {
    const plan = buildBringBack(dmTarget, enCatalog.webxdc);
    expect(plan.kind).toBe("dm");
    expect(plan.text).toBe("Let's continue with Chess");
    if (plan.kind !== "dm") throw new Error("dm");
    expect(plan.target.peerAccountId).toBe(PEER);
    expect(plan.target.replyTo?.targetId).toBe("d-1");
    expect(plan.target.replyTo?.authorAccountId).toBe(PEER);
    expect(plan.target.replyTo?.own).toBe(false);
  });

  it("answers a channel Yapp's create operation, inside its thread when it sits in one", () => {
    const plan = buildBringBack({ ...channelTarget, thread: "anchor-1" }, enCatalog.webxdc);
    if (plan.kind !== "channel") throw new Error("channel");
    expect(plan.target).toMatchObject({ spaceId: "s-1", channelId: "c-1", thread: "anchor-1" });
    expect(plan.target.replyTo?.targetId).toBe("op-1");
    expect(plan.target.replyTo?.own).toBe(true);
    expect(buildBringBack(channelTarget, enCatalog.webxdc).kind).toBe("channel");
    expect((buildBringBack(channelTarget, enCatalog.webxdc) as { target: object }).target).not.toHaveProperty("thread");
  });

  it("is written in the sender's language", () => {
    expect(buildBringBack(dmTarget, trCatalog.webxdc).text).toBe("Chess ile devam edelim");
  });

  it("keys the chat's composer the way the composer attaches", () => {
    expect(bringBackComposerKey(dmTarget)).toBe(`${ME}:${PEER}`);
    expect(bringBackComposerKey(channelTarget)).toBe("s-1:c-1");
    expect(bringBackComposerKey({ ...channelTarget, thread: "t" } as BringBackTarget)).toBe("s-1:c-1.t");
  });

  it("quotes the reader's own Yapp message without a name", () => {
    expect(bringBackReply(channelTarget).authorName).toBe("");
    expect(bringBackReply(dmTarget).authorName).toBe("Mira");
  });
});

describe("where the action is offered", () => {
  const dmInstance = {
    instance: "i-1", peerAccountId: PEER, createdBy: PEER, context: "dm", manifestName: "Chess", iconHash: null,
    bundleHash: "h", deliveryId: "d-1", bundleContentId: "c", bundleFileName: "chess.xdc", bundleBytes: 1,
    lastSerial: 0, lastSeenSerial: 0, summary: null, needsNewer: false,
  } as WebxdcInstance;
  const channelInstance = {
    instance: "i-2", roomId: "s-1", channelId: "c-1", operationId: "op-1", createdBy: ME, context: "group",
    manifestName: "Chess", iconHash: null, bundleHash: "h", bundleOriginId: "o", bundleFileName: "chess.xdc",
    bundleBytes: 1, lastSerial: 0, lastSeenSerial: 0, summary: null, needsNewer: false,
  } as WebxdcChannelInstance;

  it("builds the target from the open Yapp, none for an app room", () => {
    expect(bringBackTargetOfRunner(ME, { kind: "dm", peerAccountId: PEER, name: "Mira" }, dmInstance, "Mira"))
      .toMatchObject({ kind: "dm", deliveryId: "d-1", name: "Chess" });
    expect(bringBackTargetOfRunner(ME, { kind: "channel", roomId: "s-1", channelId: "c-1", name: "x" }, channelInstance, "Me"))
      .toMatchObject({ kind: "channel", operationId: "op-1" });
    expect(bringBackTargetOfRunner(ME, { kind: "room", roomId: "s-1", channelId: "c-1", name: "x" }, channelInstance, "Me")).toBeNull();
  });

  const session = (patch: Partial<MyYappSession>): MyYappSession => ({
    instance: "i-1", manifestName: "Yappers", iconHash: null, createdBy: PEER, place: { kind: "dm", peerAccountId: PEER },
    messageId: "d-1", lastActivityMs: 1, isHost: false, hasUnseen: false, needsNewer: false, ...patch,
  });

  it("builds the target from a My Yapps row, with the name a Yapp may not borrow from the product", () => {
    expect(bringBackTargetOfSession(ME, session({}))).toMatchObject({ kind: "dm", deliveryId: "d-1", name: "Yapp" });
    const channel = bringBackTargetOfSession(ME, session({
      place: { kind: "channel", roomId: "s-1", channelId: "c-1", spaceName: "S", channelName: "general", appRoom: false },
      messageId: "op-9", manifestName: "Chess",
    }));
    expect(channel).toMatchObject({ kind: "channel", operationId: "op-9", name: "Chess" });
  });

  it("offers nothing for an app room, a row without its message or a Yapp that needs a newer Yappers", () => {
    const room = { kind: "channel" as const, roomId: "s-1", channelId: "c-1", spaceName: "S", channelName: "r", appRoom: true };
    expect(bringBackTargetOfSession(ME, session({ place: room }))).toBeNull();
    expect(bringBackTargetOfSession(ME, session({ messageId: null }))).toBeNull();
    expect(bringBackTargetOfSession(ME, session({ needsNewer: true }))).toBeNull();
  });
});

describe("the one-a-minute guard", () => {
  it("refuses the same instance for a minute and lets it through after", async () => {
    const d = deps();
    let now = 1_000_000;
    d.now = () => now;
    expect(await bringBackToChat(dmTarget, enCatalog.webxdc, d)).toEqual({ status: "sent" });
    now += 20_000;
    expect(await bringBackToChat(dmTarget, enCatalog.webxdc, d)).toEqual({ status: "throttled", waitMs: BRING_BACK_INTERVAL_MS - 20_000 });
    expect(d.enqueueDirect).toHaveBeenCalledTimes(1);
    now += BRING_BACK_INTERVAL_MS - 20_000;
    expect(await bringBackToChat(dmTarget, enCatalog.webxdc, d)).toEqual({ status: "sent" });
    expect(d.enqueueDirect).toHaveBeenCalledTimes(2);
  });

  it("is per instance and per account", async () => {
    const d = deps();
    await bringBackToChat(dmTarget, enCatalog.webxdc, d);
    expect((await bringBackToChat({ ...dmTarget, instance: "other" }, enCatalog.webxdc, d)).status).toBe("sent");
    expect((await bringBackToChat({ ...dmTarget, accountId: "z".repeat(64) }, enCatalog.webxdc, d)).status).toBe("sent");
  });

  it("takes the minute before the send runs, so a double press sends once", async () => {
    const d = deps();
    const first = bringBackToChat(channelTarget, enCatalog.webxdc, d);
    const second = await bringBackToChat(channelTarget, enCatalog.webxdc, d);
    expect(second.status).toBe("throttled");
    expect((await first).status).toBe("sent");
    expect(d.enqueueChannel).toHaveBeenCalledTimes(1);
  });

  it("forgets what is older than the minute", () => {
    const throttle = createBringBackThrottle();
    throttle.reserve("a", "old", 0);
    throttle.reserve("a", "new", BRING_BACK_INTERVAL_MS + 5);
    expect(Object.keys(throttle.store.getState().last)).toEqual(["a:new"]);
  });
});

describe("a channel's slow mode", () => {
  it("refuses while the reader's wait runs and does not spend the minute", async () => {
    const d = deps({ pacing: async () => ({ ...openPacing, wait: { pace: "slowMode", untilMs: 1_030_000 } }) });
    const refused = await bringBackToChat(channelTarget, enCatalog.webxdc, d);
    expect(refused).toEqual({ status: "paced", wait: { pace: "slowMode", leftMs: 30_000, untilMs: 1_030_000 } });
    expect(d.enqueueChannel).not.toHaveBeenCalled();
    expect(d.throttle.waitMs(ME, "i-2", 1_000_000)).toBe(0);
  });

  it("sends when the reader is exempt or the pacing cannot be read (the backend decides)", async () => {
    const exempt = deps({ pacing: async () => ({ ...openPacing, exempt: true, wait: { pace: "slowMode", untilMs: 2_000_000 } }) });
    expect((await bringBackToChat(channelTarget, enCatalog.webxdc, exempt)).status).toBe("sent");
    const broken = deps({ pacing: async () => { throw new Error("busy"); } });
    expect((await bringBackToChat(channelTarget, enCatalog.webxdc, broken)).status).toBe("sent");
  });

  it("does not read pacing for a DM", async () => {
    const pacing = vi.fn(async () => openPacing);
    const d = deps({ pacing });
    await bringBackToChat(dmTarget, enCatalog.webxdc, d);
    expect(pacing).not.toHaveBeenCalled();
  });
});
