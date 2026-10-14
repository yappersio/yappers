import { beforeEach, describe, expect, it, vi } from "vitest";

import { scopedChannelMessages } from "../../bridge/scopedMessagesBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import {
  scopedApproveMessage,
  scopedSetWordFilter,
  type ScopedWordFilterRule,
} from "../../bridge/scopedWordFilterBridge";

import { scopedChannelMessagesKey } from "./scopedSpaceQueryRuntime";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import {
  approvalNotice,
  approveHeldMessageAction,
  HELD_GONE_CODE,
  saveScopedWordFilterAction,
} from "./scopedWordFilterActions";

vi.mock("../../bridge/scopedMessagesBridge", () => ({
  scopedChannelMessages: vi.fn(),
  scopedMarkChannelRead: vi.fn(),
}));
vi.mock("../../bridge/scopedWordFilterBridge", () => ({
  scopedSetWordFilter: vi.fn(),
  scopedApproveMessage: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const CREATE_ID = "c".repeat(64);
const REVISION_ID = "d".repeat(64);

const RULE: ScopedWordFilterRule = {
  entries: [{ text: "casino", matchMode: "word", action: "hold" }],
  presets: [{ list: "english", action: "mask" }],
  holdDays: 7,
};

beforeEach(() => {
  vi.mocked(scopedChannelMessages).mockReset();
  vi.mocked(scopedSetWordFilter).mockReset();
  vi.mocked(scopedApproveMessage).mockReset();
});

describe("saveScopedWordFilterAction", () => {
  it("hands the rule to the bridge as it is and says something changed when the backend wrote", async () => {
    vi.mocked(scopedSetWordFilter).mockResolvedValue({ operationIds: ["1".repeat(64)] });
    const result = await saveScopedWordFilterAction(SPACE_ID, RULE);
    expect(scopedSetWordFilter).toHaveBeenCalledWith(SPACE_ID, RULE);
    expect(result).toEqual({ ok: true, changed: true });
  });

  it("says nothing changed when the rule was already what the Space has", async () => {
    vi.mocked(scopedSetWordFilter).mockResolvedValue({ operationIds: [] });
    expect(await saveScopedWordFilterAction(SPACE_ID, RULE)).toEqual({ ok: true, changed: false });
  });

  it("returns the backend's code rather than throwing, e.g. for a reader who may not moderate", async () => {
    vi.mocked(scopedSetWordFilter).mockRejectedValue({ code: "scoped_rejected" });
    expect(await saveScopedWordFilterAction(SPACE_ID, RULE)).toEqual({
      ok: false,
      errorCode: "scoped_rejected",
    });
  });

  it("returns a code for a failure that carries none (the backend cannot be reached)", async () => {
    vi.mocked(scopedSetWordFilter).mockRejectedValue(new Error("boom"));
    expect(await saveScopedWordFilterAction(SPACE_ID, RULE)).toEqual({
      ok: false,
      errorCode: "backend_unavailable",
    });
  });
});

describe("approveHeldMessageAction", () => {
  function heldMessage(reviewed: boolean) {
    return {
      messageId: CREATE_ID,
      createOperationId: CREATE_ID,
      authorAccountId: "e".repeat(64),
      authorDeviceId: "f".repeat(64),
      createdAtMs: 1,
      edited: false,
      content: { kind: "available" as const, text: "casino", attachments: [] },
      delivery: null,
      reactions: [],
      pinned: false,
      blockedAuthor: false,
      replyTo: null,
      review: reviewed
        ? { revisionOperationId: REVISION_ID, entries: ["casino"], expiresAtMs: 9_000_000 }
        : null,
    };
  }

  it("approves the held revision of that message, then reads the channel's page again", async () => {
    vi.mocked(scopedApproveMessage).mockResolvedValue({ operationId: "1".repeat(64) });
    vi.mocked(scopedChannelMessages).mockResolvedValue({ messages: [heldMessage(false)], nextCursor: null });
    const store = createScopedSpaceQueryStore();

    const result = await approveHeldMessageAction(store, SPACE_ID, CHANNEL_ID, CREATE_ID, REVISION_ID);

    expect(result).toEqual({ ok: true });
    expect(scopedApproveMessage).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, CREATE_ID, REVISION_ID);
    expect(scopedChannelMessages).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, null, 50);
    // The page the store holds is the one read after the approval: the note is gone from the message.
    const entry = store.getState().entries[scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID)];
    expect(entry).toMatchObject({ kind: "messages", status: "ready" });
    expect(entry?.kind === "messages" ? entry.messages[0]?.review : undefined).toBeNull();
  });

  it("reads the page again for a revision that waits no more, so the timeline shows what became of it", async () => {
    vi.mocked(scopedApproveMessage).mockRejectedValue({ code: HELD_GONE_CODE });
    vi.mocked(scopedChannelMessages).mockResolvedValue({ messages: [], nextCursor: null });
    const store = createScopedSpaceQueryStore();

    const result = await approveHeldMessageAction(store, SPACE_ID, CHANNEL_ID, CREATE_ID, REVISION_ID);

    expect(result).toEqual({ ok: false, errorCode: HELD_GONE_CODE });
    expect(scopedChannelMessages).toHaveBeenCalledTimes(1);
  });

  it("leaves the store alone when the backend refuses for any other reason", async () => {
    vi.mocked(scopedApproveMessage).mockRejectedValue({ code: "scoped_rejected" });
    const store = createScopedSpaceQueryStore();

    const result = await approveHeldMessageAction(store, SPACE_ID, CHANNEL_ID, CREATE_ID, REVISION_ID);

    expect(result).toEqual({ ok: false, errorCode: "scoped_rejected" });
    expect(scopedChannelMessages).not.toHaveBeenCalled();
    expect(store.getState().entries[scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID)]).toBeUndefined();
  });
});

describe("approvalNotice", () => {
  const en = enCatalog.wordFilter.section;
  const errors = enCatalog.scopedSpaces;

  it("says the message was approved", () => {
    expect(approvalNotice({ ok: true }, CREATE_ID, en, errors, () => undefined)).toEqual({
      tone: "positive",
      title: "Message approved.",
    });
  });

  it("says a revision that waits no more waits no more, and offers no retry", () => {
    const notice = approvalNotice({ ok: false, errorCode: HELD_GONE_CODE }, CREATE_ID, en, errors, () => undefined);
    expect(notice).toEqual({ tone: "info", title: "That message no longer waits for review." });
  });

  it("names any other refusal in words, replaces its own earlier notice, and retries on request", () => {
    const retry = vi.fn();
    const notice = approvalNotice({ ok: false, errorCode: "scoped_rejected" }, CREATE_ID, en, errors, retry);
    expect(notice).toMatchObject({
      tone: "danger",
      title: "Yappers could not approve the message.",
      description: "Could not complete this action. Try again; if it persists, report the detail code. Detail code: scoped_rejected",
      dedupeKey: `held-approve:${CREATE_ID}`,
    });
    expect(notice.action?.label).toBe("Retry");
    notice.action?.onAction();
    expect(retry).toHaveBeenCalledTimes(1);
  });

  it("gives another message its own notice", () => {
    const failed = { ok: false as const, errorCode: "scoped_rejected" };
    const first = approvalNotice(failed, "1".repeat(64), en, errors, () => undefined);
    const second = approvalNotice(failed, "2".repeat(64), en, errors, () => undefined);
    expect(first.dedupeKey).not.toBe(second.dedupeKey);
  });

  it("speaks Turkish when handed the Turkish words", () => {
    const tr = trCatalog.wordFilter.section;
    const notice = approvalNotice(
      { ok: false, errorCode: "scoped_rejected" },
      CREATE_ID,
      tr,
      trCatalog.scopedSpaces,
      () => undefined,
    );
    expect(notice.title).toBe("Yappers mesaj\u0131 onaylayamad\u0131.");
    expect(approvalNotice({ ok: true }, CREATE_ID, tr, trCatalog.scopedSpaces, () => undefined).title).toBe(
      "Mesaj onayland\u0131.",
    );
  });
});
