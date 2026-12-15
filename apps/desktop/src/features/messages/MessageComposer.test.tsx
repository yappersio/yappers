import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { SpaceAttachmentSelection } from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, countRole, hasPart, parseMarkup, textContent, type MarkupNode } from "../../test/markup";
import type { ComposerReply } from "../composer/replyModel";

import { drainWebxdcDraft, receiveWebxdcDraft } from "../webxdc/webxdcDraft";

import { MessageComposer } from "./MessageComposer";
import { conversationDrafts } from "../composer/conversationDrafts";
import { dmDraftKey } from "./dmDrafts";
import { IDLE_TRAY, useDmTray, type DmTray } from "./dmTrayStore";

// A static render reads a store's initial state only, so the tray of this conversation is scripted,
// and so is the reply a row began.
vi.mock("./dmTrayStore", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./dmTrayStore")>()),
  useDmTray: vi.fn(),
}));
const waiting = vi.hoisted(() => ({ reply: null as ComposerReply | null }));
vi.mock("../composer/replyStore", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../composer/replyStore")>()),
  useComposerReply: () => waiting.reply,
}));

const ACCOUNT_ID = "a".repeat(64);
const PEER_ID = "b".repeat(64);

function selection(files: readonly [string, string][]): SpaceAttachmentSelection {
  return {
    selectionToken: "token",
    files: files.map(([fileName, sizeBytes]) => ({ fileName, sizeBytes })),
    expiresAtMs: String(Date.now() + 600_000),
    generation: 0,
  };
}

function render(tray: Partial<DmTray> = {}, locale: "en" | "tr" = "en") {
  vi.mocked(useDmTray).mockReturnValue({ ...IDLE_TRAY, ...tray });
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <MessageComposer accountId={ACCOUNT_ID} peerAccountId={PEER_ID} peerName="Aiko" />
    </I18nProvider>,
  );
}

beforeEach(() => {
  vi.mocked(useDmTray).mockReset();
  waiting.reply = null;
});

describe("the DM composer's attachments (test round 1, T29h)", () => {
  it("counts only the next message while a long one is being saved", () => {
    const key = dmDraftKey(`${ACCOUNT_ID}:${PEER_ID}`);
    try {
      conversationDrafts.type(key, "x".repeat(3999));
      conversationDrafts.submit(key);
      conversationDrafts.setFree(key, "hi");
      const html = render();
      expect(byRole(html, "button", "Send")?.attrs["aria-disabled"]).toBeUndefined();
      expect(html).not.toContain("4,002");
    } finally {
      conversationDrafts.forget(key);
    }
  });
  it("offers the attach button, and shows no tray while nothing is picked", () => {
    const html = render();
    expect(byRole(html, "button", "Attach files")).not.toBeNull();
    expect(hasPart(html, "attachment-tray", "root")).toBe(false);
    // The send shortcut is known; no visible line restates it.
    expect(html).not.toContain("Enter to send");
    // A dropped text belongs to the draft.
    expect(html).toContain('data-drop-text=""');
    // A text DM counts characters, as in Spaces: the counter shows only near 4,000.
    expect(html).not.toContain(" / 4,000");
  });

  it("shows the picked files as the tray, one card each, and counts the caption in characters", () => {
    const html = render({ selection: selection([["report.pdf", "2000"], ["photo.png", "40000"]]) });
    expect(hasPart(html, "attachment-tray", "root")).toBe(true);
    expect(countRole(html, "listitem")).toBe(2);
    expect(html).toContain("report.pdf");
    expect(html).toContain("photo.png");
    // A caption counts characters as a text DM does: the counter shows only near 4,000.
    expect(html).not.toContain(" / 16,384");
    expect(html).not.toContain(" / 4,000");
    // Files alone are a message: Send is available with an empty caption.
    expect(byRole(html, "button", "Send")?.attrs["aria-disabled"]).toBeUndefined();
  });

  it("marks a picked file the send would refuse, and says why", () => {
    const html = render({ selection: selection([["empty.txt", "0"]]) });
    expect(html).toContain('data-state="error"');
    expect(html).toContain("Empty file");
  });

  it("shows the removal that is running in its card, and keeps the other cards' buttons from starting another", () => {
    const html = render({
      selection: selection([["a.pdf", "10"], ["b.pdf", "10"]]),
      work: { kind: "removing", index: 1 },
    });
    expect(html).toContain("Removing\u{2026}");
    expect(html).toContain("data-removing");
    expect(byRole(html, "button", "Remove a.pdf")?.attrs["aria-disabled"]).toBe("true");
  });

  it("marks the attach button busy while the picker is open", () => {
    const html = render({ work: { kind: "picking" } });
    expect(byRole(html, "button", "Attach files")?.attrs["aria-busy"]).toBe("true");
  });

  it("says in the feedback strip how the last pick, removal or send of files failed", () => {
    expect(render({ errorCode: "space_attachment_picker_unavailable" })).toContain(
      "The file picker is unavailable right now.",
    );
    // A selection that expired is emptied with its reason, so the reader knows to pick again.
    expect(render({ errorCode: "space_attachment_selection_expired" })).toContain(
      "Selected attachments expired. Choose them again.",
    );
    expect(render({ errorCode: "dm_attachment_storage_unavailable" })).toContain(
      "This device could not read or save the file.",
    );
  });

  it("shows a Yapp's sendToChat text as this conversation's draft", () => {
    const target = { kind: "dm" as const, peerAccountId: PEER_ID };
    receiveWebxdcDraft({
      instance: "f".repeat(32),
      target,
      text: "Here is the file you asked for",
      selection: null,
    });
    const input = byRole(render(), "textbox", "Message to Aiko");
    expect(input).not.toBeNull();
    expect(textContent(input!)).toContain("Here is the file you asked for");
    drainWebxdcDraft(target);
  });

  it("speaks Turkish", () => {
    const html = render({ selection: selection([["report.pdf", "2000"]]) }, "tr");
    expect(byRole(html, "button", "Dosya ekle")).not.toBeNull();
    expect(byRole(html, "button", "Gönder")).not.toBeNull();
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
  targetId: "e".repeat(32),
  authorAccountId: PEER_ID,
  authorName: "Aiko",
  own: false,
  excerpt: "Did you see Kenji's photo?",
  hasAttachments: false,
};

describe("the DM composer's replies, mentions and emoji (test round 1, wave 4)", () => {
  it("shows no strip until a row's Reply begins an answer", () => {
    expect(part(render(), "context").attrs["data-state"]).toBe("closed");
  });

  it("shows who is answered and the start of the message above the input", () => {
    waiting.reply = ANSWERED;
    const html = render();
    expect(part(html, "context").attrs["data-state"]).toBe("open");
    expect(part(html, "context").attrs["data-kind"]).toBe("reply");
    expect(textContent(part(html, "context-title"))).toBe("Replying to Aiko");
    expect(textContent(part(html, "context-excerpt"))).toBe("Did you see Kenji's photo?");
    expect(byRole(html, "button", "Cancel reply")).not.toBeNull();
  });

  it("keeps the input and Send as they are while an answer waits (a reply is not an edit)", () => {
    waiting.reply = ANSWERED;
    const html = render();
    expect(byRole(html, "button", "Send")?.attrs["data-mode"]).toBe("send");
    expect(byRole(html, "button", "Attach files")).not.toBeNull();
    expect(byRole(html, "textbox", "Message to Aiko")).not.toBeNull();
  });

  it("answers the reader's own message as a reply to yourself", () => {
    waiting.reply = { ...ANSWERED, own: true, authorName: "" };
    expect(textContent(part(render(), "context-title"))).toBe("Replying to yourself");
  });

  it("speaks Turkish", () => {
    waiting.reply = ANSWERED;
    expect(textContent(part(render({}, "tr"), "context-title"))).toBe("Aiko kişisine yanıt");
  });

  it("offers the emoji picker beside the input", () => {
    const html = render();
    expect(byRole(html, "button", "Emoji, GIFs and stickers")).not.toBeNull();
    expect(part(html, "bar").attrs["data-trailing"]).toBe("");
  });

  it("marks the attach button busy while pasted or dropped files are being added", () => {
    const html = render({
      selection: selection([["report.pdf", "2000"]]),
      work: { kind: "adding" },
    });
    expect(byRole(html, "button", "Attach files")?.attrs["aria-busy"]).toBe("true");
  });
});
