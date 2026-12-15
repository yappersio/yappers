import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart, parseMarkup, textContent, type MarkupNode } from "../../test/markup";
import type { ComposerReply } from "../composer/replyModel";
import { conversationDrafts } from "../composer/conversationDrafts";
import type { ComposerPasteOptions } from "../composer/useComposerPaste";
import { confirmQueue } from "../../shared/ui/overlay/useConfirm";
import { drainWebxdcDraft, receiveWebxdcDraft } from "../webxdc/webxdcDraft";

import {
  createScopedComposerLifetime,
  pickScopedComposerAttachments,
  releaseScopedComposerSelection,
  setScopedComposerSelection,
  ScopedComposer,
  scopedDraftKey,
} from "./ScopedComposer";
import { discardScopedAttachmentSelection, pickScopedAttachments } from "./scopedAttachmentActions";
import { scopedChannelSource } from "./scopedSendQueue";

vi.mock("./scopedAttachmentActions", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./scopedAttachmentActions")>()),
  pickScopedAttachments: vi.fn(),
  discardScopedAttachmentSelection: vi.fn(),
}));

// A static render reads a store's initial state only, so the reply a row began is scripted.
const waiting = vi.hoisted(() => ({ reply: null as ComposerReply | null }));
vi.mock("../composer/replyStore", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../composer/replyStore")>()),
  useComposerReply: () => waiting.reply,
}));

beforeEach(() => {
  waiting.reply = null;
  vi.mocked(pickScopedAttachments).mockReset();
  vi.mocked(discardScopedAttachmentSelection).mockReset();
  vi.mocked(discardScopedAttachmentSelection).mockResolvedValue({ selection: null, errorCode: null });
});

const ACCOUNT_ID = "f".repeat(64);
const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);

const paste = vi.hoisted(() => ({
  addFiles: vi.fn<ComposerPasteOptions["addFiles"]>(),
  options: null as ComposerPasteOptions | null,
  handler: null as ReturnType<typeof import("../composer/useComposerPaste").useComposerPaste> | null,
}));
vi.mock("../composer/useComposerPaste", async load => {
  const original = await load<typeof import("../composer/useComposerPaste")>();
  return { ...original, useComposerPaste(options: ComposerPasteOptions) {
    paste.options = { ...options, addFiles: paste.addFiles };
    paste.handler = original.useComposerPaste(paste.options);
    return paste.handler;
  } };
});

it.each(["prompt", "lookup"])("uses only the paste's own private names if the draft changes during the %s", async when => {
  const key = scopedDraftKey(SPACE_ID, CHANNEL_ID);
  const draft = "#include ";
  const pasted = `#include <stdio.h>\n#staff ${"x".repeat(2001)}`;
  const known = vi.spyOn(scopedChannelSource, "known").mockReturnValue([
    { channelId: CHANNEL_ID, name: "staff", channelType: "text", isPrivate: true },
  ]);
  const load = vi.spyOn(scopedChannelSource, "load").mockImplementation(async () => {
    if (when === "lookup") paste.options!.value = draft.repeat(2);
  });
  try {
    conversationDrafts.replace(key, 0, 0, draft, { reference: { kind: "channel", id: CHANNEL_ID, start: 0, end: 8 } });
    paste.addFiles.mockReset().mockResolvedValue({ kind: "added" });
    render();
    paste.handler!({
      clipboardData: { files: [], getData: () => pasted },
      currentTarget: { selectionStart: draft.length, selectionEnd: draft.length },
      preventDefault() {},
    } as unknown as Parameters<NonNullable<typeof paste.handler>>[0]);
    if (when === "prompt") paste.options!.value = draft.repeat(2);
    confirmQueue.settle(confirmQueue.head()!.id, { status: "confirmed" });
    await vi.waitFor(() => expect(paste.addFiles).toHaveBeenCalledOnce());
    expect(await paste.addFiles.mock.calls[0]![0][0]!.content.text()).toBe(pasted.replace("#staff", "#…"));
  } finally {
    known.mockRestore();
    load.mockRestore();
    conversationDrafts.forget(key);
    confirmQueue.drain();
  }
});

it.each(["before", "after"])("only stages editable text when confirming a paste %s a pending save", async when => {
  const key = scopedDraftKey(SPACE_ID, CHANNEL_ID);
  const long = "x".repeat(2001);
  try {
    conversationDrafts.replace(key, 0, 0, "#staff ", { reference: { kind: "channel", id: CHANNEL_ID, start: 0, end: 6 } });
    const pending = conversationDrafts.submit(key)!;
    conversationDrafts.setFree(key, "abc");
    paste.addFiles.mockReset().mockResolvedValue({ kind: "added" });
    const field = textContent(byRole(render(), "textbox", "Message #news")!);
    paste.handler!({
      clipboardData: { files: [], getData: () => long },
      currentTarget: { selectionStart: field.length - 2, selectionEnd: field.length - 1 },
      preventDefault() {},
    } as unknown as Parameters<NonNullable<typeof paste.handler>>[0]);
    if (when === "after") conversationDrafts.accept(key, pending.id);
    confirmQueue.settle(confirmQueue.head()!.id, { status: "confirmed" });
    await vi.waitFor(() => expect(paste.addFiles).toHaveBeenCalledOnce());
    expect(await paste.addFiles.mock.calls[0]![0][0]!.content.text()).toBe(`a${long}c`);
    if (when === "before") conversationDrafts.accept(key, pending.id);
    expect(conversationDrafts.read(key).text).toBe("");
  } finally {
    conversationDrafts.forget(key);
    confirmQueue.drain();
  }
});

describe("ScopedComposer attachment lifetime", () => {
  const picked = {
    selectionToken: "picked", generation: 0, expiresAtMs: "9999999999999",
    files: [{ fileName: "photo.png", sizeBytes: "10" }],
  };

  it.each(["unmount", "hide", "hide and re-show"])(
    "discards a native selection that returns after %s", async (change) => {
      const lifetime = createScopedComposerLifetime();
      lifetime.resume();
      const revision = lifetime.capture();
      let finish!: (result: { selection: typeof picked; errorCode: null }) => void;
      vi.mocked(pickScopedAttachments).mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
      const result = pickScopedComposerAttachments(SPACE_ID, CHANNEL_ID, () => lifetime.current(revision));
      lifetime.pause();
      if (change === "hide and re-show") lifetime.resume();
      finish({ selection: picked, errorCode: null });
      expect(await result).toBeNull();
      expect(discardScopedAttachmentSelection).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, picked);
    },
  );

  it("accepts a picker result belonging to the visible composer", async () => {
    const lifetime = createScopedComposerLifetime();
    lifetime.resume();
    const revision = lifetime.capture();
    vi.mocked(pickScopedAttachments).mockResolvedValueOnce({ selection: picked, errorCode: null });
    expect(await pickScopedComposerAttachments(SPACE_ID, CHANNEL_ID, () => lifetime.current(revision)))
      .toEqual({ selection: picked, errorCode: null });
    expect(discardScopedAttachmentSelection).not.toHaveBeenCalled();
  });

  it("does not discard a cancelled picker after leaving", async () => {
    vi.mocked(pickScopedAttachments).mockResolvedValueOnce({ selection: null, errorCode: null });
    expect(await pickScopedComposerAttachments(SPACE_ID, CHANNEL_ID, () => false)).toBeNull();
    expect(discardScopedAttachmentSelection).not.toHaveBeenCalled();
  });

  it("invalidates old work across Activity cleanup and resumes a fresh lifetime", () => {
    const lifetime = createScopedComposerLifetime();
    lifetime.resume();
    const old = lifetime.capture();
    expect(lifetime.current(old)).toBe(true);
    lifetime.pause();
    expect(lifetime.current(old)).toBe(false);
    lifetime.resume();
    expect(lifetime.current(old)).toBe(false);
    expect(lifetime.current(lifetime.capture())).toBe(true);
  });

  it("clears a hidden composer's held tray before discarding and never discards it twice", () => {
    const held = { current: picked as typeof picked | null };
    releaseScopedComposerSelection(SPACE_ID, CHANNEL_ID, held);
    expect(held.current).toBeNull();
    expect(discardScopedAttachmentSelection).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, picked);
    releaseScopedComposerSelection(SPACE_ID, CHANNEL_ID, held);
    expect(discardScopedAttachmentSelection).toHaveBeenCalledTimes(1);
  });

  it("owns a settled selection before rendering so immediate cleanup discards it", () => {
    const held = { current: null as typeof picked | null };
    const publish = vi.fn(() => {
      expect(held.current).toBe(picked);
      releaseScopedComposerSelection(SPACE_ID, CHANNEL_ID, held);
    });
    setScopedComposerSelection(held, picked, publish);
    expect(publish).toHaveBeenCalledWith(picked);
    expect(held.current).toBeNull();
    expect(discardScopedAttachmentSelection).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, picked);
  });
});

function render({ readOnly = false, editing = null }: { readOnly?: boolean; editing?: ScopedMessage | null } = {}) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedComposer
        accountId={ACCOUNT_ID}
        spaceId={SPACE_ID}
        channelId={CHANNEL_ID}
        channelName="news"
        readOnly={readOnly}
        canAttach
        canPoll={false}
        members={null}
        contacts={[]}
        localName={null}
        editing={editing}
        onEditLast={() => {}}
        onEditEnd={() => {}}
      />
    </I18nProvider>,
  );
}

// Design-system 6.50 and 10.2, over P1E's HubComposer.
describe("ScopedComposer", () => {
  it("shows a Yapp's sendToChat text as this channel's draft", () => {
    const target = { kind: "space" as const, spaceId: SPACE_ID, channelId: CHANNEL_ID };
    receiveWebxdcDraft({
      instance: "e".repeat(32),
      target,
      text: "The poll result is ready",
      selection: null,
    });
    const input = byRole(render(), "textbox", "Message #news");
    expect(input).not.toBeNull();
    expect(textContent(input!)).toContain("The poll result is ready");
    drainWebxdcDraft(target);
  });

  it("is a named multi-line input with attach and send", () => {
    const html = render();
    expect(byRole(html, "textbox", "Message #news")).not.toBeNull();
    expect(html).toContain("<textarea");
    expect(html).toContain('placeholder="Message #news"');
    // The counter, not the input, bounds the 4,000 characters (code points).
    expect(html).not.toMatch(/maxlength=/i);
    expect(byRole(html, "button", "Attach files")).not.toBeNull();
    expect(byRole(html, "button", "Send")).not.toBeNull();
    expect(html).not.toContain("Enter to send");
    expect(html).not.toContain("data-read-only");
    // A dropped text belongs to the draft.
    expect(html).toContain('data-drop-text=""');
  });

  it("keeps the typing line's room above the input, empty until someone types", () => {
    const html = render();
    expect(hasPart(html, "space-composer", "typing")).toBe(true);
    expect(hasPart(html, "typing-line", "root")).toBe(true);
    expect(byRole(html, "status")?.attrs["data-state"]).toBe("off");
    expect(html.indexOf('data-scope="typing-line"')).toBeLessThan(html.indexOf("<textarea"));
    // A read-only channel has no composer, so no line either.
    expect(hasPart(render({ readOnly: true }), "typing-line", "root")).toBe(false);
  });

  it("is replaced by its strip in a read-only channel (design-system 10.2)", () => {
    const html = render({ readOnly: true });
    expect(html).toContain("data-read-only");
    expect(html).toContain("You can read this channel but not post in it.");
    expect(html).not.toContain("<textarea");
    expect(html).not.toContain("data-drop-text");
    expect(byRole(html, "button", "Attach files")).toBeNull();
    expect(byRole(html, "button", "Send")).toBeNull();
  });

  it("opens the edit strip for the reader's own message", () => {
    const editing: ScopedMessage = {
      messageId: "m".repeat(64),
      createOperationId: "o".repeat(64),
      authorAccountId: "c".repeat(64),
      authorDeviceId: "e".repeat(64),
      createdAtMs: 1,
      edited: false,
      content: { kind: "available", text: "typo here", attachments: [] },
      delivery: "sent",
      reactions: [],
      pinned: false,
      blockedAuthor: false,
      replyTo: null,
    };
    const html = render({ editing });
    expect(html).toContain("Editing message");
    expect(byRole(html, "button", "Cancel edit")).not.toBeNull();
    expect(byRole(html, "button", "Attach files")).toBeNull();
    const deleted = render({ editing: { ...editing, content: { kind: "deleted" } } });
    expect(deleted).toContain("This message was deleted");
  });
});

/** The element of the composer called `name`. */
function part(html: string, name: string): MarkupNode {
  const visit = (node: MarkupNode): MarkupNode | null => {
    if (node.attrs["data-scope"] === "composer" && node.attrs["data-part"] === name) return node;
    for (const child of node.children) {
      const found = visit(child);
      if (found !== null) return found;
    }
    return null;
  };
  const found = visit(parseMarkup(html));
  expect(found, name).not.toBeNull();
  return found as MarkupNode;
}

const ANSWERED: ComposerReply = {
  targetId: "o".repeat(64),
  authorAccountId: "c".repeat(64),
  authorName: "Aiko Tanaka",
  own: false,
  excerpt: "Shonan-Shinjuku line, 8:12",
  hasAttachments: false,
};

const OWN_TEXT: ScopedMessage = {
  messageId: "m".repeat(64),
  createOperationId: "p".repeat(64),
  authorAccountId: ACCOUNT_ID,
  authorDeviceId: "e".repeat(64),
  createdAtMs: 1,
  edited: false,
  content: { kind: "available", text: "typo here", attachments: [] },
  delivery: "sent",
  reactions: [],
  pinned: false,
  blockedAuthor: false,
  replyTo: null,
};

// Test round 1, wave 4 (the composer lane): replies, the emoji button, the suggestion list's wiring.
describe("ScopedComposer replies and emoji", () => {
  it("shows no strip until a row's Reply begins an answer", () => {
    expect(part(render(), "context").attrs["data-state"]).toBe("closed");
  });

  it("shows who is answered and the start of the message above the input", () => {
    waiting.reply = ANSWERED;
    const html = render();
    expect(part(html, "context").attrs["data-state"]).toBe("open");
    expect(part(html, "context").attrs["data-kind"]).toBe("reply");
    expect(textContent(part(html, "context-title"))).toBe("Replying to Aiko Tanaka");
    expect(textContent(part(html, "context-excerpt"))).toBe("Shonan-Shinjuku line, 8:12");
    expect(byRole(html, "button", "Cancel reply")).not.toBeNull();
  });

  it("keeps attaching and sending as they are while an answer waits (a reply is not an edit)", () => {
    waiting.reply = ANSWERED;
    const html = render();
    expect(byRole(html, "button", "Attach files")).not.toBeNull();
    expect(byRole(html, "button", "Send")?.attrs["data-mode"]).toBe("send");
  });

  it("gives the strip to an edit and keeps the answer waiting behind it", () => {
    waiting.reply = ANSWERED;
    const html = render({ editing: OWN_TEXT });
    expect(part(html, "context").attrs["data-kind"]).toBe("edit");
    expect(textContent(part(html, "context-title"))).toBe("Editing message");
    expect(byRole(html, "button", "Cancel reply")).toBeNull();
  });

  it("has no strip in a channel the reader may not write in", () => {
    waiting.reply = ANSWERED;
    const html = render({ readOnly: true });
    expect(html).not.toContain('data-part="context"');
  });

  it("offers the emoji picker beside the input, not while editing or in a read-only channel", () => {
    const html = render();
    expect(byRole(html, "button", "Emoji, GIFs and stickers")).not.toBeNull();
    expect(part(html, "bar").attrs["data-trailing"]).toBe("");
    expect(byRole(render({ readOnly: true }), "button", "Emoji, GIFs and stickers")).toBeNull();
  });

  it("announces no suggestion list before an @ is typed", () => {
    const input = byRole(render(), "textbox", "Message #news");
    expect(input?.attrs["aria-controls"]).toBeUndefined();
    expect(input?.attrs["aria-activedescendant"]).toBeUndefined();
  });
});
