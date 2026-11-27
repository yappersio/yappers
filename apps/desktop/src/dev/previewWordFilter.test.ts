// The preview's word filter (`e2e/preview/scoped-word-filter.mjs`) through the real bridge parsers:
// every mocked answer must be a shape the bridge accepts, and the mock must keep the rules the
// Moderation section and the timeline show (a rule per Space that the commands really change; setting
// it and reviewing need `moderate_messages`; a block match refuses a send with
// `scoped_word_filter_blocked`; a hold match sends the message held, shown to its author and to
// moderators only and gone after the hold days; a mask match shows `***`; an approval of a revision
// that waits no more is `scoped_not_found`).

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  buildPreviewWorld,
  createScopedBackend,
  previewIds,
  type PreviewHost,
} from "../../e2e/preview/index.mjs";
import { commandErrorCode } from "../bridge/backend";
import {
  scopedChannelMessages,
  scopedEditMessage,
  scopedSendMessage,
} from "../bridge/scopedMessagesBridge";
import {
  scopedApproveMessage,
  scopedCheckOutgoingText,
  scopedHeldMessages,
  scopedSetWordFilter,
  scopedWordFilter,
  type ScopedWordFilterRule,
} from "../bridge/scopedWordFilterBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

const DAY_MS = 24 * 60 * 60 * 1_000;
/** Tokyo Crew: the local account is an Admin there, so it holds `moderate_messages`. */
const TOKYO = previewIds.space("tokyo");
const TOKYO_GENERAL = previewIds.channel("tokyo", "general");
/** Yappers Dev: the local account is a plain member. */
const HUB_DEV = previewIds.space("hub-dev");
const HUB_DEV_CHAT = previewIds.channel("hub-dev", "dev");
const AIKO = previewIds.account("aiko");
const ADA = previewIds.account("ada");
const LOCAL = previewIds.localAccountId;

const RULE: ScopedWordFilterRule = {
  entries: [
    { text: "casino", matchMode: "word", action: "hold" },
    { text: "salak", matchMode: "prefix", action: "block" },
    { text: "follow4follow", matchMode: "word", action: "mask" },
  ],
  presets: [{ list: "english", action: "mask" }],
  holdDays: 7,
};

interface Emitted {
  event: string;
  payload: unknown;
}

function install() {
  const emitted: Emitted[] = [];
  const host: PreviewHost = {
    emit: (event, payload) => {
      emitted.push({ event, payload });
    },
    revision: () => 12,
    accountId: () => LOCAL,
    deviceId: () => previewIds.localDeviceId,
    schedule: () => undefined,
  };
  const backend = createScopedBackend(buildPreviewWorld("default"), host);
  vi.mocked(invoke).mockImplementation((command, args) => backend.invoke(command, args));
  const scopesOf = () =>
    emitted.flatMap((entry) =>
      entry.event === "app-state-changed"
        ? ((entry.payload as { scopes: { kind: string }[] }).scopes ?? [])
        : [],
    );
  return { emitted, scopesOf };
}

async function code(promise: Promise<unknown>): Promise<string> {
  try {
    await promise;
  } catch (error) {
    return commandErrorCode(error);
  }
  throw new Error("expected a refusal");
}

async function newestOf(spaceId: string, channelId: string) {
  return (await scopedChannelMessages(spaceId, channelId, null, 5)).messages[0];
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
  vi.mocked(listen).mockResolvedValue(vi.fn());
});

describe("preview word filter: the rule", () => {
  it("starts empty with seven hold days, and says who may change it", async () => {
    install();
    expect(await scopedWordFilter(TOKYO)).toEqual({
      entries: [],
      presets: [],
      holdDays: 7,
      canModerate: true,
    });
    expect((await scopedWordFilter(HUB_DEV)).canModerate).toBe(false);
  });

  it("keeps what is set, in order, with the built-in lists in their fixed order", async () => {
    install();
    await scopedSetWordFilter(TOKYO, {
      ...RULE,
      presets: [
        { list: "turkish", action: "hold" },
        { list: "english", action: "mask" },
      ],
      holdDays: 30,
    });
    const filter = await scopedWordFilter(TOKYO);
    expect(filter.entries).toEqual(RULE.entries);
    expect(filter.presets).toEqual([
      { list: "english", action: "mask" },
      { list: "turkish", action: "hold" },
    ]);
    expect(filter.holdDays).toBe(30);
    // Another Space's rule is its own.
    expect((await scopedWordFilter(previewIds.space("istanbul"))).entries).toEqual([]);
  });

  it("writes only the parts that change, and says nothing was written for the same rule", async () => {
    install();
    expect((await scopedSetWordFilter(TOKYO, RULE)).operationIds).toHaveLength(2);
    expect((await scopedSetWordFilter(TOKYO, RULE)).operationIds).toEqual([]);
    const promo = { text: "promo", matchMode: "word" as const, action: "hold" as const };
    const moreWords = { ...RULE, entries: [...RULE.entries, promo] };
    expect((await scopedSetWordFilter(TOKYO, moreWords)).operationIds).toHaveLength(1);
    expect((await scopedSetWordFilter(TOKYO, { ...moreWords, holdDays: 9 })).operationIds).toHaveLength(1);
  });

  it("tells the Space's screens only when something changed", async () => {
    const { scopesOf } = install();
    await scopedSetWordFilter(TOKYO, RULE);
    const afterFirst = scopesOf().filter((scope) => scope.kind === "space").length;
    expect(afterFirst).toBe(1);
    await scopedSetWordFilter(TOKYO, RULE);
    expect(scopesOf().filter((scope) => scope.kind === "space")).toHaveLength(afterFirst);
  });

  it("refuses a member without the permission, for the rule and for the queue alike", async () => {
    install();
    expect(await code(scopedSetWordFilter(HUB_DEV, RULE))).toBe("scoped_rejected");
    expect(await code(scopedHeldMessages(HUB_DEV))).toBe("scoped_rejected");
    expect(await code(scopedWordFilter("f".repeat(64)))).toBe("scoped_not_found");
  });
});

describe("preview word filter: the composer's check", () => {
  it("names what would refuse and what would hold a text (whole words and starts, folded)", async () => {
    install();
    await scopedSetWordFilter(TOKYO, RULE);
    expect(await scopedCheckOutgoingText(TOKYO, "hello there")).toEqual({ blocked: [], held: [], blockedReasons: [], heldReasons: [] });
    expect(await scopedCheckOutgoingText(TOKYO, "buy CASINO now")).toEqual({
      blocked: [],
      held: ["casino"],
      blockedReasons: [],
      heldReasons: [],
    });
    expect(await scopedCheckOutgoingText(TOKYO, "sen salaklar\u0131n biri")).toEqual({
      blocked: ["salak*"],
      held: [],
      blockedReasons: [],
      heldReasons: [],
    });
    // A word that only contains an entry is not that entry.
    expect(await scopedCheckOutgoingText(TOKYO, "casinos")).toEqual({ blocked: [], held: [], blockedReasons: [], heldReasons: [] });
    expect(await scopedCheckOutgoingText(TOKYO, "casino salak")).toEqual({
      blocked: ["salak*"],
      held: ["casino"],
      blockedReasons: [],
      heldReasons: [],
    });
  });

  it("is open to every member, with or without the permission", async () => {
    install();
    expect(await scopedCheckOutgoingText(HUB_DEV, "hello")).toEqual({ blocked: [], held: [], blockedReasons: [], heldReasons: [] });
  });
});

describe("preview word filter: sends and edits", () => {
  it("refuses a send the filter blocks, and stores nothing of it", async () => {
    install();
    await scopedSetWordFilter(TOKYO, RULE);
    const before = await newestOf(TOKYO, TOKYO_GENERAL);
    expect(await code(scopedSendMessage(TOKYO, TOKYO_GENERAL, "you salak"))).toBe(
      "scoped_word_filter_blocked",
    );
    expect((await newestOf(TOKYO, TOKYO_GENERAL))?.messageId).toBe(before?.messageId);
  });

  it("sends a message the filter holds with a review, shown to its author", async () => {
    install();
    await scopedSetWordFilter(TOKYO, RULE);
    const sent = await scopedSendMessage(TOKYO, TOKYO_GENERAL, "try the casino");
    const message = await newestOf(TOKYO, TOKYO_GENERAL);
    expect(message?.messageId).toBe(sent.messageId);
    expect(message?.review?.entries).toEqual(["casino"]);
    const left = (message?.review?.expiresAtMs ?? 0) - Date.now();
    expect(left).toBeGreaterThan(6.9 * DAY_MS);
    expect(left).toBeLessThanOrEqual(7 * DAY_MS);
  });

  it("holds for the number of days the rule says", async () => {
    install();
    await scopedSetWordFilter(TOKYO, { ...RULE, holdDays: 2 });
    await scopedSendMessage(TOKYO, TOKYO_GENERAL, "casino");
    const left = ((await newestOf(TOKYO, TOKYO_GENERAL))?.review?.expiresAtMs ?? 0) - Date.now();
    expect(left).toBeGreaterThan(1.9 * DAY_MS);
    expect(left).toBeLessThanOrEqual(2 * DAY_MS);
  });

  it("sends a clean message plainly", async () => {
    install();
    await scopedSetWordFilter(TOKYO, RULE);
    await scopedSendMessage(TOKYO, TOKYO_GENERAL, "see you at nine");
    expect((await newestOf(TOKYO, TOKYO_GENERAL))?.review ?? null).toBeNull();
  });

  it("filters an edit like a send: refused, held, or cleared", async () => {
    install();
    await scopedSetWordFilter(TOKYO, RULE);
    const sent = await scopedSendMessage(TOKYO, TOKYO_GENERAL, "see you at nine");
    const operationId = (await newestOf(TOKYO, TOKYO_GENERAL))?.createOperationId ?? "";

    expect(await code(scopedEditMessage(TOKYO, TOKYO_GENERAL, operationId, "salak"))).toBe(
      "scoped_word_filter_blocked",
    );
    expect((await newestOf(TOKYO, TOKYO_GENERAL))?.messageId).toBe(sent.messageId);
    expect((await newestOf(TOKYO, TOKYO_GENERAL))?.review ?? null).toBeNull();

    await scopedEditMessage(TOKYO, TOKYO_GENERAL, operationId, "casino tonight");
    expect((await newestOf(TOKYO, TOKYO_GENERAL))?.review?.entries).toEqual(["casino"]);

    await scopedEditMessage(TOKYO, TOKYO_GENERAL, operationId, "cinema tonight");
    expect((await newestOf(TOKYO, TOKYO_GENERAL))?.review ?? null).toBeNull();
  });

  it("shows a masked word as *** in the timeline and keeps the text itself", async () => {
    install();
    await scopedSetWordFilter(TOKYO, RULE);
    await scopedSendMessage(TOKYO, TOKYO_GENERAL, "please follow4follow me");
    expect((await newestOf(TOKYO, TOKYO_GENERAL))?.content).toEqual({
      kind: "available",
      text: "please *** me",
      attachments: [],
      gif: null,
      gifInvalid: false,
      sticker: null,
    });
    // Masking a built-in list's word too (a mild stand-in list).
    await scopedSendMessage(TOKYO, TOKYO_GENERAL, "oh darn it");
    expect((await newestOf(TOKYO, TOKYO_GENERAL))?.content).toMatchObject({ text: "oh *** it" });
  });
});

describe("preview word filter: the review queue", () => {
  async function hold(text = "a casino offer") {
    await invoke("preview_hold_message", {
      spaceId: TOKYO,
      channelId: TOKYO_GENERAL,
      authorAccountId: AIKO,
      text,
      entries: ["casino"],
    });
  }

  it("lists what is held, newest first, with the channel each waits in", async () => {
    install();
    await scopedSetWordFilter(TOKYO, RULE);
    await invoke("preview_hold_message", {
      spaceId: TOKYO,
      channelId: TOKYO_GENERAL,
      authorAccountId: AIKO,
      text: "older",
      entries: ["casino"],
      createdAtMs: Date.now() - 60_000,
    });
    await hold("newer");
    const held = await scopedHeldMessages(TOKYO);
    expect(held.map((entry) => entry.message.content)).toEqual([
      { kind: "available", text: "newer", attachments: [], gif: null, gifInvalid: false, sticker: null },
      { kind: "available", text: "older", attachments: [], gif: null, gifInvalid: false, sticker: null },
    ]);
    expect(held.every((entry) => entry.channelId === TOKYO_GENERAL)).toBe(true);
    expect(held[0]?.message.authorAccountId).toBe(AIKO);
    expect(held[0]?.message.review?.entries).toEqual(["casino"]);
  });

  it("shows the local moderator another member's held message in the timeline", async () => {
    install();
    await hold();
    expect((await newestOf(TOKYO, TOKYO_GENERAL))?.review?.entries).toEqual(["casino"]);
  });

  it("hides another member's held message from a member who does not moderate", async () => {
    install();
    await invoke("preview_hold_message", {
      spaceId: HUB_DEV,
      channelId: HUB_DEV_CHAT,
      authorAccountId: ADA,
      text: "a casino offer",
      entries: ["casino"],
    });
    const page = await scopedChannelMessages(HUB_DEV, HUB_DEV_CHAT, null, 50);
    expect(page.messages.some((message) => message.review != null)).toBe(false);
  });

  it("shows a member their own held message even without the permission", async () => {
    install();
    await invoke("preview_hold_message", {
      spaceId: HUB_DEV,
      channelId: HUB_DEV_CHAT,
      authorAccountId: LOCAL,
      text: "my casino offer",
      entries: ["casino"],
    });
    const mine = (await scopedChannelMessages(HUB_DEV, HUB_DEV_CHAT, null, 50)).messages.find(
      (message) => message.review != null,
    );
    expect(mine?.authorAccountId).toBe(LOCAL);
    // The queue is a moderator's, whoever wrote what is in it.
    expect(await code(scopedHeldMessages(HUB_DEV))).toBe("scoped_rejected");
  });

  it("drops a held message when its days are over, from the timeline and the queue", async () => {
    install();
    await scopedSetWordFilter(TOKYO, RULE);
    await invoke("preview_hold_message", {
      spaceId: TOKYO,
      channelId: TOKYO_GENERAL,
      authorAccountId: AIKO,
      text: "long gone casino",
      entries: ["casino"],
      createdAtMs: Date.now() - 8 * DAY_MS,
    });
    expect(await scopedHeldMessages(TOKYO)).toEqual([]);
    const page = await scopedChannelMessages(TOKYO, TOKYO_GENERAL, null, 200);
    expect(
      page.messages.some(
        (message) => message.content.kind === "available" && message.content.text === "long gone casino",
      ),
    ).toBe(false);
  });

  it("approves the revision held: the note goes and the queue is shorter", async () => {
    const { scopesOf } = install();
    await hold();
    const [held] = await scopedHeldMessages(TOKYO);
    const review = held?.message.review;
    expect(review).toBeDefined();
    const before = scopesOf().length;

    await scopedApproveMessage(
      TOKYO,
      held?.channelId ?? "",
      held?.message.createOperationId ?? "",
      review?.revisionOperationId ?? "",
    );

    expect(await scopedHeldMessages(TOKYO)).toEqual([]);
    expect((await newestOf(TOKYO, TOKYO_GENERAL))?.review ?? null).toBeNull();
    expect(scopesOf().slice(before)).toContainEqual({
      kind: "spaceChannel",
      spaceId: TOKYO,
      channelId: TOKYO_GENERAL,
    });
  });

  it("says a revision that waits no more is not found: approved already, or another revision", async () => {
    install();
    await hold();
    const [held] = await scopedHeldMessages(TOKYO);
    const channelId = held?.channelId ?? "";
    const createId = held?.message.createOperationId ?? "";
    const revisionId = held?.message.review?.revisionOperationId ?? "";

    expect(await code(scopedApproveMessage(TOKYO, channelId, createId, "9".repeat(64)))).toBe(
      "scoped_not_found",
    );
    await scopedApproveMessage(TOKYO, channelId, createId, revisionId);
    expect(await code(scopedApproveMessage(TOKYO, channelId, createId, revisionId))).toBe(
      "scoped_not_found",
    );
    expect(await code(scopedApproveMessage(TOKYO, channelId, "8".repeat(64), revisionId))).toBe(
      "scoped_not_found",
    );
  });

  it("refuses an approval to a member who does not moderate", async () => {
    install();
    expect(
      await code(scopedApproveMessage(HUB_DEV, HUB_DEV_CHAT, "1".repeat(64), "2".repeat(64))),
    ).toBe("scoped_rejected");
  });
});
