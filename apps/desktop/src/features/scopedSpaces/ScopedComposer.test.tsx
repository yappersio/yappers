import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart, parseMarkup, textContent, type MarkupNode } from "../../test/markup";
import type { ComposerReply } from "../composer/replyModel";

import { ScopedComposer } from "./ScopedComposer";

// A static render reads a store's initial state only, so the reply a row began is scripted.
const waiting = vi.hoisted(() => ({ reply: null as ComposerReply | null }));
vi.mock("../composer/replyStore", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../composer/replyStore")>()),
  useComposerReply: () => waiting.reply,
}));

beforeEach(() => {
  waiting.reply = null;
});

const ACCOUNT_ID = "f".repeat(64);
const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);

function render({ readOnly = false, editing = null }: { readOnly?: boolean; editing?: ScopedMessage | null } = {}) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedComposer
        accountId={ACCOUNT_ID}
        spaceId={SPACE_ID}
        channelId={CHANNEL_ID}
        channelName="news"
        readOnly={readOnly}
        members={null}
        contacts={[]}
        localName={null}
        editing={editing}
        onEditLast={() => {}}
        onEditEnd={() => {}}
        securityNote={null}
      />
    </I18nProvider>,
  );
}

// Design-system 6.50 and 10.2, over P1E's HubComposer.
describe("ScopedComposer", () => {
  it("is a named multi-line input with attach and send", () => {
    const html = render();
    expect(byRole(html, "textbox", "Message #news")).not.toBeNull();
    expect(html).toContain("<textarea");
    expect(html).toContain('placeholder="Message #news"');
    expect(html).toMatch(/maxlength="4000"/i);
    expect(byRole(html, "button", "Attach files")).not.toBeNull();
    expect(byRole(html, "button", "Send")).not.toBeNull();
    expect(html).not.toContain("data-read-only");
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
    expect(byRole(html, "button", "Emoji")).not.toBeNull();
    expect(part(html, "bar").attrs["data-trailing"]).toBe("");
    expect(byRole(render({ readOnly: true }), "button", "Emoji")).toBeNull();
  });

  it("announces no suggestion list before an @ is typed", () => {
    const input = byRole(render(), "textbox", "Message #news");
    expect(input?.attrs["aria-controls"]).toBeUndefined();
    expect(input?.attrs["aria-activedescendant"]).toBeUndefined();
  });
});
