import { describe, expect, it } from "vitest";

import { parseScopedMessage, parseScopedMessageArray } from "./scopedMessageDto";

const MESSAGE_ID = "1".repeat(64);
const OPERATION_ID = "2".repeat(64);
const AUTHOR_ACCOUNT_ID = "3".repeat(64);
const AUTHOR_DEVICE_ID = "4".repeat(64);
const ATTACHMENT_ORIGIN_ID = "5".repeat(64);

function baseMessage(content: unknown) {
  return {
    messageId: MESSAGE_ID,
    createOperationId: OPERATION_ID,
    authorAccountId: AUTHOR_ACCOUNT_ID,
    authorDeviceId: AUTHOR_DEVICE_ID,
    createdAtMs: 1_737_000_000_000,
    edited: false,
    content,
  };
}

describe("parseScopedMessage: available content", () => {
  it("accepts a text-only message", () => {
    const parsed = parseScopedMessage(
      baseMessage({ kind: "available", text: "hello scoped", attachments: [] }),
    );
    expect(parsed).toEqual({
      messageId: MESSAGE_ID,
      createOperationId: OPERATION_ID,
      authorAccountId: AUTHOR_ACCOUNT_ID,
      authorDeviceId: AUTHOR_DEVICE_ID,
      createdAtMs: 1_737_000_000_000,
      edited: false,
      content: { kind: "available", text: "hello scoped", attachments: [] },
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
    };
    const parsed = parseScopedMessage(
      baseMessage({ kind: "available", text: null, attachments: [attachment] }),
    );
    expect(parsed.content).toEqual({
      kind: "available",
      text: null,
      attachments: [attachment],
    });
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
        parseScopedMessage(baseMessage({ kind: "available", text: null, attachments: [attachment] })),
      ).not.toThrow();
    },
  );

  it("rejects a present-but-empty text (the wire payload folds that into null)", () => {
    expect(() =>
      parseScopedMessage(baseMessage({ kind: "available", text: "", attachments: [] })),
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
  it.each(["keyPending", "contentPending", "deleted", "malformed"] as const)(
    "accepts the %s marker with no other fields",
    (kind) => {
      expect(parseScopedMessage(baseMessage({ kind })).content).toEqual({ kind });
    },
  );

  it.each(["keyPending", "contentPending", "deleted", "malformed"] as const)(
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
