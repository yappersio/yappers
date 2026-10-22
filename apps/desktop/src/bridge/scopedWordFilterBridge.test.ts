import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  isScopedWordFilterEntryText,
  scopedApproveMessage,
  scopedCheckOutgoingText,
  scopedHeldMessages,
  scopedSetWordFilter,
  scopedWordFilter,
  scopedWordFilterEntryFromLabel,
  scopedWordFilterEntryLabel,
  type ScopedWordFilterRule,
} from "./scopedWordFilterBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);
const OPERATION_ID = "3".repeat(64);
const REVISION_ID = "4".repeat(64);

const FILTER = {
  entries: [
    { text: "spam", matchMode: "word", action: "block" },
    { text: "salak", matchMode: "prefix", action: "hold" },
  ],
  presets: [{ list: "english", action: "mask" }],
  holdDays: 7,
  canModerate: true,
};

const RULE: ScopedWordFilterRule = {
  entries: [
    { text: "spam", matchMode: "word", action: "block" },
    { text: "salak", matchMode: "prefix", action: "hold" },
  ],
  presets: [{ list: "english", action: "mask" }],
  holdDays: 7,
};

const HELD_MESSAGE = {
  messageId: "5".repeat(64),
  createOperationId: OPERATION_ID,
  authorAccountId: "6".repeat(64),
  authorDeviceId: "7".repeat(64),
  createdAtMs: 1_737_000_000_000,
  edited: false,
  content: { kind: "available", text: "more *** now", attachments: [] },
  delivery: null,
  reactions: [],
  pinned: false,
  blockedAuthor: false,
  newcomer: false, roleMention: false,
  replyTo: null,
  review: {
    revisionOperationId: REVISION_ID,
    entries: ["pills"],
    expiresAtMs: 1_737_604_800_000,
  },
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("entry texts and labels", () => {
  it("admits the texts the protocol admits", () => {
    for (const text of ["spam", "hate speech", "\u0131\u015f\u00e7i", "4ss", "a".repeat(64)]) {
      expect(isScopedWordFilterEntryText(text), text).toBe(true);
    }
    for (const text of ["", " spam", "spam ", "sp*m", "sp\u0007am", "!!!", "a".repeat(65)]) {
      expect(isScopedWordFilterEntryText(text), text).toBe(false);
    }
    // 64 bytes, not 64 characters: 33 two-byte letters are over the bound.
    expect(isScopedWordFilterEntryText("\u015f".repeat(32))).toBe(true);
    expect(isScopedWordFilterEntryText("\u015f".repeat(33))).toBe(false);
  });

  it("reads a trailing star as a prefix entry and writes it back", () => {
    const prefix = scopedWordFilterEntryFromLabel("  salak* ", "hold");
    expect(prefix).toEqual({ text: "salak", matchMode: "prefix", action: "hold" });
    expect(scopedWordFilterEntryLabel(prefix!)).toBe("salak*");
    const word = scopedWordFilterEntryFromLabel("spam", "mask");
    expect(word).toEqual({ text: "spam", matchMode: "word", action: "mask" });
    expect(scopedWordFilterEntryLabel(word!)).toBe("spam");
    for (const label of ["*", "**", "sp*m", "  "]) {
      expect(scopedWordFilterEntryFromLabel(label, "mask"), label).toBeNull();
    }
  });
});

describe("scopedWordFilter", () => {
  it("parses the filter", async () => {
    vi.mocked(invoke).mockResolvedValue(FILTER);
    await expect(scopedWordFilter(SPACE_ID)).resolves.toEqual(FILTER);
    expect(invoke).toHaveBeenCalledWith("scoped_word_filter", { spaceId: SPACE_ID });
  });

  it("rejects unknown names, extra keys and hold days out of range", async () => {
    for (const malformed of [
      { ...FILTER, entries: [{ text: "spam", matchMode: "whole", action: "mask" }] },
      { ...FILTER, entries: [{ text: "spam", matchMode: "word", action: "delete" }] },
      { ...FILTER, presets: [{ list: "dutch", action: "mask" }] },
      { ...FILTER, holdDays: 0 },
      { ...FILTER, holdDays: 91 },
      { ...FILTER, extra: true },
    ]) {
      vi.mocked(invoke).mockResolvedValue(malformed);
      await expect(scopedWordFilter(SPACE_ID)).rejects.toThrow();
    }
  });

  it("pre-validates spaceId before invoking", async () => {
    await expect(scopedWordFilter("short")).rejects.toThrow("spaceId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("scopedSetWordFilter", () => {
  it("passes the rule through and accepts an empty write", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationIds: [OPERATION_ID] });
    await expect(scopedSetWordFilter(SPACE_ID, RULE)).resolves.toEqual({
      operationIds: [OPERATION_ID],
    });
    expect(invoke).toHaveBeenCalledWith("scoped_set_word_filter", {
      spaceId: SPACE_ID,
      entries: RULE.entries,
      presets: RULE.presets,
      holdDays: 7,
    });
    vi.mocked(invoke).mockResolvedValue({ operationIds: [] });
    await expect(scopedSetWordFilter(SPACE_ID, RULE)).resolves.toEqual({ operationIds: [] });
  });

  it("refuses a malformed rule before invoking", async () => {
    const tooMany = Array.from({ length: 1_001 }, (_, index) => ({
      text: `word${index}`,
      matchMode: "word" as const,
      action: "mask" as const,
    }));
    for (const rule of [
      { ...RULE, entries: tooMany },
      { ...RULE, entries: [{ text: "sp*m", matchMode: "word" as const, action: "mask" as const }] },
      {
        ...RULE,
        presets: [
          { list: "english" as const, action: "mask" as const },
          { list: "english" as const, action: "hold" as const },
        ],
      },
      { ...RULE, holdDays: 0 },
      { ...RULE, holdDays: 1.5 },
    ]) {
      await expect(scopedSetWordFilter(SPACE_ID, rule)).rejects.toThrow();
    }
    expect(invoke).not.toHaveBeenCalled();
  });

  it("passes a backend refusal through untouched", async () => {
    vi.mocked(invoke).mockRejectedValue({ code: "scoped_rejected" });
    await expect(scopedSetWordFilter(SPACE_ID, RULE)).rejects.toEqual({
      code: "scoped_rejected",
    });
  });
});

describe("scopedHeldMessages", () => {
  it("parses each held message with its channel and review", async () => {
    vi.mocked(invoke).mockResolvedValue({
      messages: [{ channelId: CHANNEL_ID, message: HELD_MESSAGE }],
    });
    const held = await scopedHeldMessages(SPACE_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_held_messages", { spaceId: SPACE_ID });
    expect(held).toHaveLength(1);
    expect(held[0].channelId).toBe(CHANNEL_ID);
    expect(held[0].message.review).toEqual(HELD_MESSAGE.review);
  });

  it("rejects a queued message that does not wait for review", async () => {
    vi.mocked(invoke).mockResolvedValue({
      messages: [{ channelId: CHANNEL_ID, message: { ...HELD_MESSAGE, review: null } }],
    });
    await expect(scopedHeldMessages(SPACE_ID)).rejects.toThrow();
  });
});

describe("scopedApproveMessage", () => {
  it("names the message and its held revision", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    await expect(
      scopedApproveMessage(SPACE_ID, CHANNEL_ID, OPERATION_ID, REVISION_ID),
    ).resolves.toEqual({ operationId: OPERATION_ID });
    expect(invoke).toHaveBeenCalledWith("scoped_approve_message", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      createOperationId: OPERATION_ID,
      revisionOperationId: REVISION_ID,
    });
  });

  it("pre-validates every id before invoking", async () => {
    await expect(
      scopedApproveMessage(SPACE_ID, CHANNEL_ID, OPERATION_ID, "short"),
    ).rejects.toThrow("revisionOperationId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("scopedCheckOutgoingText", () => {
  it("parses the entries that refuse and hold the text", async () => {
    vi.mocked(invoke).mockResolvedValue({ blocked: ["spam"], held: ["salak*"] });
    await expect(scopedCheckOutgoingText(SPACE_ID, "spam salaklar")).resolves.toEqual({
      blocked: ["spam"],
      held: ["salak*"],
    });
    expect(invoke).toHaveBeenCalledWith("scoped_check_outgoing_text", {
      spaceId: SPACE_ID,
      text: "spam salaklar",
    });
  });

  it("rejects a malformed check", async () => {
    vi.mocked(invoke).mockResolvedValue({ blocked: [""], held: [] });
    await expect(scopedCheckOutgoingText(SPACE_ID, "x")).rejects.toThrow();
  });
});
