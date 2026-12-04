import { describe, expect, it } from "vitest";

import { messageMarkers } from "../features/scopedSpaces/messageMarkers";
import { parseScopedMessage, parseScopedMessageArray } from "./scopedMessageDto";

const MESSAGE_ID = "1".repeat(64);
const OPERATION_ID = "2".repeat(64);
const AUTHOR_ACCOUNT_ID = "3".repeat(64);
const AUTHOR_DEVICE_ID = "4".repeat(64);
const ATTACHMENT_ORIGIN_ID = "5".repeat(64);

const availableContent = (text: string | null, attachments: unknown[] = []) => ({
  kind: "available",
  text,
  attachments,
  gif: null,
  gifInvalid: false,
  sticker: null,
});

function baseMessage(content: unknown, delivery: unknown = null) {
  return {
    messageId: MESSAGE_ID,
    createOperationId: OPERATION_ID,
    authorAccountId: AUTHOR_ACCOUNT_ID,
    authorDeviceId: AUTHOR_DEVICE_ID,
    createdAtMs: 1_737_000_000_000,
    edited: false,
    content,
    delivery,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    newcomer: false, roleMention: false,
    replyTo: null,
    review: null,
  };
}

describe("parseScopedMessage: available content", () => {
  it("accepts a text-only message", () => {
    const parsed = parseScopedMessage(
      baseMessage(availableContent("hello scoped", [])),
    );
    expect(parsed).toEqual({
      messageId: MESSAGE_ID,
      createOperationId: OPERATION_ID,
      authorAccountId: AUTHOR_ACCOUNT_ID,
      authorDeviceId: AUTHOR_DEVICE_ID,
      createdAtMs: 1_737_000_000_000,
      edited: false,
      content: availableContent("hello scoped", []),
      delivery: null,
      reactions: [],
      pinned: false,
      blockedAuthor: false,
      newcomer: false, roleMention: false,
      replyTo: null,
      review: null,
    });
  });

  it("accepts a null-text message carrying one attachment", () => {
    const attachment = {
      originOperationId: ATTACHMENT_ORIGIN_ID,
      fileName: "note.txt",
      mediaType: "text/plain",
      ciphertextBytes: 128,
      plaintextBytes: 96,
      state: "available",
      wait: null,
    };
    const parsed = parseScopedMessage(
      baseMessage(availableContent(null, [attachment])),
    );
    expect(parsed.content).toEqual(availableContent(null, [attachment]));
  });

  it.each(["not_downloaded", "pending", "invalid"] as const)(
    "accepts attachment state %s",
    (state) => {
      const attachment = {
        originOperationId: ATTACHMENT_ORIGIN_ID,
        fileName: "note.txt",
        mediaType: "text/plain",
        ciphertextBytes: 1,
        plaintextBytes: 1,
        state,
      };
      expect(() =>
        parseScopedMessage(baseMessage(availableContent(null, [attachment]))),
      ).not.toThrow();
    },
  );

  it("rejects a present-but-empty text (the wire payload folds that into null)", () => {
    expect(() =>
      parseScopedMessage(baseMessage(availableContent("", []))),
    ).toThrow();
  });

  it("rejects an extra or missing key on the content object", () => {
    expect(() =>
      parseScopedMessage(
        baseMessage({ kind: "available", text: null, attachments: [], extra: true }),
      ),
    ).toThrow();
    expect(() => parseScopedMessage(baseMessage({ kind: "available", text: null }))).toThrow();
  });

  it("rejects an attachment with an extra key, a bad id, or an unknown state", () => {
    const attachment = {
      originOperationId: ATTACHMENT_ORIGIN_ID,
      fileName: "note.txt",
      mediaType: "text/plain",
      ciphertextBytes: 1,
      plaintextBytes: 1,
      state: "available",
    };
    expect(() =>
      parseScopedMessage(
        baseMessage({ kind: "available", text: null, attachments: [{ ...attachment, extra: 1 }] }),
      ),
    ).toThrow();
    expect(() =>
      parseScopedMessage(
        baseMessage({
          kind: "available",
          text: null,
          attachments: [{ ...attachment, originOperationId: "short" }],
        }),
      ),
    ).toThrow();
    expect(() =>
      parseScopedMessage(
        baseMessage({
          kind: "available",
          text: null,
          attachments: [{ ...attachment, state: "downloading" }],
        }),
      ),
    ).toThrow();
  });
});

describe("parseScopedMessage: marker content kinds", () => {
  it.each(["keyPending", "contentPending", "deleted", "malformed", "needsNewerVersion"] as const)(
    "accepts the %s marker with no other fields",
    (kind) => {
      expect(parseScopedMessage(baseMessage({ kind })).content).toEqual({ kind });
    },
  );

  it.each(["keyPending", "contentPending", "deleted", "malformed", "needsNewerVersion"] as const)(
    "rejects the %s marker carrying an extra field",
    (kind) => {
      expect(() => parseScopedMessage(baseMessage({ kind, text: null }))).toThrow();
    },
  );

  it("rejects an unrecognised content kind", () => {
    expect(() => parseScopedMessage(baseMessage({ kind: "archived" }))).toThrow();
  });

  it("rejects the camelCase-mismatched Rust variant name (wrong tag casing)", () => {
    expect(() => parseScopedMessage(baseMessage({ kind: "key_pending" }))).toThrow();
    expect(() => parseScopedMessage(baseMessage({ kind: "KeyPending" }))).toThrow();
  });
});

describe("parseScopedMessage: delivery (ADR 0055 plan slice M07e2, owner decision 57)", () => {
  it('accepts "sent", "delivered" and null', () => {
    expect(parseScopedMessage(baseMessage({ kind: "deleted" }, "sent")).delivery).toBe("sent");
    expect(parseScopedMessage(baseMessage({ kind: "deleted" }, "delivered")).delivery).toBe(
      "delivered",
    );
    expect(parseScopedMessage(baseMessage({ kind: "deleted" }, null)).delivery).toBeNull();
  });

  it("rejects an unrecognised delivery value", () => {
    expect(() => parseScopedMessage(baseMessage({ kind: "deleted" }, "read"))).toThrow();
    expect(() => parseScopedMessage(baseMessage({ kind: "deleted" }, "Sent"))).toThrow();
  });

  it("rejects a message missing the delivery key", () => {
    const { delivery: _delivery, ...withoutDelivery } = baseMessage({ kind: "deleted" }, "sent");
    expect(() => parseScopedMessage(withoutDelivery)).toThrow();
  });
});

describe("parseScopedMessage: reactions and pinned (ADR 0055 plan slice S42d)", () => {
  const chip = { emoji: "\u{1f44d}", count: 2, reactedByMe: true };
  const heart = { emoji: "\u{2764}\u{fe0f}", count: 1, reactedByMe: false };

  it("accepts reaction chips and the pinned flag", () => {
    const parsed = parseScopedMessage({
      ...baseMessage({ kind: "deleted" }),
      reactions: [chip, heart],
      pinned: true,
    });
    expect(parsed.reactions).toEqual([chip, heart]);
    expect(parsed.pinned).toBe(true);
  });

  it("rejects a malformed chip, a repeated emoji and more than twenty chips", () => {
    const withReactions = (reactions: unknown) =>
      parseScopedMessage({ ...baseMessage({ kind: "deleted" }), reactions });
    expect(() => withReactions([{ ...chip, extra: true }])).toThrow();
    expect(() => withReactions([{ ...chip, emoji: "" }])).toThrow();
    expect(() => withReactions([{ ...chip, count: 0 }])).toThrow();
    expect(() => withReactions([{ ...chip, count: -1 }])).toThrow();
    expect(() => withReactions([{ ...chip, reactedByMe: "yes" }])).toThrow();
    expect(() => withReactions([chip, chip])).toThrow();
    const many = Array.from({ length: 21 }, (_, index) => ({ ...chip, emoji: `e${index}` }));
    expect(() => withReactions(many)).toThrow();
    expect(() => withReactions({})).toThrow();
  });

  it("rejects a message missing either key or with a non-boolean pinned flag", () => {
    const { reactions: _reactions, ...withoutReactions } = baseMessage({ kind: "deleted" });
    expect(() => parseScopedMessage(withoutReactions)).toThrow();
    const { pinned: _pinned, ...withoutPinned } = baseMessage({ kind: "deleted" });
    expect(() => parseScopedMessage(withoutPinned)).toThrow();
    expect(() =>
      parseScopedMessage({ ...baseMessage({ kind: "deleted" }), pinned: "true" }),
    ).toThrow();
  });
});

describe("parseScopedMessage: blockedAuthor (plan slice S40)", () => {
  it("accepts the flag either way and keeps the content", () => {
    const blocked = parseScopedMessage({
      ...baseMessage(availableContent("still here", [])),
      blockedAuthor: true,
    });
    expect(blocked.blockedAuthor).toBe(true);
    expect(blocked.content).toEqual(availableContent("still here", []));
    expect(parseScopedMessage(baseMessage({ kind: "deleted" })).blockedAuthor).toBe(false);
  });

  it("rejects a message missing the flag or with a non-boolean one", () => {
    const { blockedAuthor: _blockedAuthor, ...withoutFlag } = baseMessage({ kind: "deleted" });
    expect(() => parseScopedMessage(withoutFlag)).toThrow();
    expect(() =>
      parseScopedMessage({ ...baseMessage({ kind: "deleted" }), blockedAuthor: "yes" }),
    ).toThrow();
  });
});

describe("parseScopedMessage: review (test round 1, T34)", () => {
  const REVISION_ID = "7".repeat(64);
  const review = {
    revisionOperationId: REVISION_ID,
    entries: ["pills", "salak*"],
    reasons: [],
    expiresAtMs: 1_737_604_800_000,
  };

  it("accepts a message waiting for review, and one that does not", () => {
    const held = parseScopedMessage({
      ...baseMessage(availableContent("more *** now", [])),
      review,
    });
    expect(held.review).toEqual(review);
    expect(parseScopedMessage(baseMessage({ kind: "deleted" })).review).toBeNull();
  });

  it("accepts an AutoMod reason with no word-filter entry", () => {
    const automod = { ...review, entries: [], reasons: ["link", "rate"] };
    const held = parseScopedMessage({
      ...baseMessage(availableContent("a link", [])),
      review: automod,
    });
    expect(held.review).toEqual(automod);
    expect(() =>
      parseScopedMessage({
        ...baseMessage({ kind: "deleted" }),
        review: { ...review, entries: [], reasons: [] },
      }),
    ).toThrow();
  });

  it("rejects a message missing the field or with a malformed review", () => {
    const { review: _review, ...withoutReview } = baseMessage({ kind: "deleted" });
    expect(() => parseScopedMessage(withoutReview)).toThrow();
    for (const malformed of [
      { ...review, revisionOperationId: "short" },
      { ...review, entries: [] },
      { ...review, entries: [""] },
      { ...review, expiresAtMs: -1 },
      { ...review, extra: true },
      "held",
    ]) {
      expect(() =>
        parseScopedMessage({ ...baseMessage({ kind: "deleted" }), review: malformed }),
      ).toThrow();
    }
  });
});

describe("parseScopedMessage: replyTo (test round 1, T20)", () => {
  const TARGET_ID = "6".repeat(64);
  const available = {
    targetOperationId: TARGET_ID,
    state: "available",
    authorAccountId: AUTHOR_ACCOUNT_ID,
    authorDisplayName: "Ada",
    excerpt: "lunch?",
    hasAttachments: false,
    mentionsReader: true,
    expression: null,
  };
  const deleted = {
    ...available,
    state: "deleted",
    authorDisplayName: null,
    excerpt: null,
    mentionsReader: false,
    expression: null,
  };
  const missing = {
    targetOperationId: TARGET_ID,
    state: "missing",
    authorAccountId: null,
    authorDisplayName: null,
    excerpt: null,
    hasAttachments: false,
    mentionsReader: false,
    expression: null,
  };
  const withReply = (replyTo: unknown) => ({
    ...baseMessage(availableContent("coming", [])),
    replyTo,
  });

  it.each([
    ["available", available],
    ["deleted", deleted],
    ["missing", missing],
  ])("accepts a %s target", (_label, replyTo) => {
    expect(parseScopedMessage(withReply(replyTo)).replyTo).toEqual(replyTo);
  });

  it("accepts an attachment-only target's empty excerpt", () => {
    const attachmentOnly = { ...available, excerpt: "", hasAttachments: true };
    expect(parseScopedMessage(withReply(attachmentOnly)).replyTo).toEqual(attachmentOnly);
  });

  it.each([
    ["an unknown state", { ...available, state: "gone" }],
    ["a malformed target", { ...available, targetOperationId: "short" }],
    ["an available target without its author", { ...available, authorAccountId: null }],
    ["an available target without its excerpt", { ...available, excerpt: null }],
    ["an excerpt over 120 characters", { ...available, excerpt: "x".repeat(121) }],
    ["a deleted target with an excerpt", { ...deleted, excerpt: "lunch?" }],
    ["a missing target with an author", { ...missing, authorAccountId: AUTHOR_ACCOUNT_ID }],
    ["a missing target that mentions", { ...missing, mentionsReader: true }],
    ["a missing target with attachments", { ...missing, hasAttachments: true }],
    ["an extra key", { ...missing, extra: true }],
  ])("rejects %s", (_label, replyTo) => {
    expect(() => parseScopedMessage(withReply(replyTo))).toThrow();
  });

  it("rejects a message without the replyTo key", () => {
    const { replyTo: _replyTo, ...withoutReply } = baseMessage({ kind: "deleted" });
    expect(() => parseScopedMessage(withoutReply)).toThrow();
  });
});

describe("parseScopedMessage: top-level shape", () => {
  it("rejects a message with an extra or a missing top-level key", () => {
    const valid = baseMessage({ kind: "deleted" });
    expect(() => parseScopedMessage({ ...valid, extra: true })).toThrow();
    const { edited: _edited, ...withoutEdited } = valid;
    expect(() => parseScopedMessage(withoutEdited)).toThrow();
  });

  it("rejects malformed ids and a non-boolean edited flag", () => {
    expect(() => parseScopedMessage({ ...baseMessage({ kind: "deleted" }), messageId: "x" })).toThrow();
    expect(() =>
      parseScopedMessage({ ...baseMessage({ kind: "deleted" }), edited: "false" }),
    ).toThrow();
  });
});

describe("parseScopedMessageArray", () => {
  it("parses every element and rejects a non-array", () => {
    const messages = parseScopedMessageArray(
      [baseMessage({ kind: "deleted" }), baseMessage({ kind: "malformed" })],
      "messages",
    );
    expect(messages).toHaveLength(2);
    expect(() => parseScopedMessageArray({}, "messages")).toThrow("messages is invalid");
  });
});

describe("parseScopedMessage: the arrived-after-removal note (ADR 0066)", () => {
  it("carries the note when the backend sets it and leaves it out otherwise", () => {
    const noted = parseScopedMessage({
      ...baseMessage(availableContent("late", [])),
      arrivedAfterRemoval: true,
    });
    expect(noted.arrivedAfterRemoval).toBe(true);
    const plain = parseScopedMessage(baseMessage(availableContent("plain", [])));
    expect("arrivedAfterRemoval" in plain).toBe(false);
    expect(() =>
      parseScopedMessage({ ...baseMessage(availableContent("bad", [])), arrivedAfterRemoval: "yes" }),
    ).toThrow();
  });

  it("joins the note with the edited marker", () => {
    const text = { editedMarker: "(edited)", arrivedAfterRemoval: "arrived after removal" };
    const available = availableContent("x", []) as never;
    expect(messageMarkers({ edited: false, content: available }, text)).toBeUndefined();
    expect(messageMarkers({ edited: false, content: available, arrivedAfterRemoval: true }, text)).toBe(
      "arrived after removal",
    );
    expect(messageMarkers({ edited: true, content: available, arrivedAfterRemoval: true }, text)).toBe(
      "(edited) · arrived after removal",
    );
  });
});

describe("parseScopedMessage: the forwarded label", () => {
  it("reads it when the host sends it, and its absence as not forwarded", () => {
    expect(parseScopedMessage(baseMessage(availableContent("hi"))).forwarded).toBeUndefined();
    expect(parseScopedMessage({ ...baseMessage(availableContent("hi")), forwarded: true }).forwarded).toBe(true);
  });

  it("refuses a label that is not a boolean", () => {
    expect(() => parseScopedMessage({ ...baseMessage(availableContent("hi")), forwarded: 1 })).toThrow();
  });
});

describe("parseScopedMessage: the embedded link preview", () => {
  const preview = {
    url: "https://example.com/a",
    title: "A page",
    description: "About it",
    siteName: "Example",
    thumbnail: 0,
  };
  const read = (value: unknown) =>
    parseScopedMessage({ ...baseMessage(availableContent("see https://example.com/a")), linkPreview: value });

  it("reads a full preview and a url-only one, and its absence as none", () => {
    expect(parseScopedMessage(baseMessage(availableContent("hi"))).linkPreview).toBeUndefined();
    expect(read(preview).linkPreview).toEqual(preview);
    expect(read({ url: "http://example.com/" }).linkPreview).toEqual({ url: "http://example.com/" });
  });

  it("refuses a bad url, an over-long text, a bad thumbnail index and an extra key", () => {
    for (const bad of [
      { ...preview, url: "not a url" },
      { ...preview, url: "javascript:alert(1)" },
      { ...preview, url: `https://example.com/${"a".repeat(480)}` },
      { ...preview, title: "t".repeat(161) },
      { ...preview, description: "d".repeat(241) },
      { ...preview, siteName: "s".repeat(49) },
      { ...preview, title: 7 },
      { ...preview, thumbnail: 256 },
      { ...preview, thumbnail: -1 },
      { ...preview, thumbnail: 1.5 },
      { ...preview, extra: 1 },
      { title: "no url" },
      null,
    ]) {
      expect(() => read(bad), JSON.stringify(bad)).toThrow();
    }
  });
});
