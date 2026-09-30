import { createRef } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { parseMarkup, textContent, type MarkupNode } from "../../test/markup";

import type { ComposerReply } from "./replyModel";
import { useReplyStrip } from "./useReplyStrip";

// A server render reads the store's initial state, so the reply that waits is fed to the hook here.
const waiting = vi.hoisted(() => ({ reply: null as ComposerReply | null }));
vi.mock("./replyStore", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./replyStore")>()),
  useComposerReply: () => waiting.reply,
}));

const AIKO: ComposerReply = {
  targetId: "o".repeat(64),
  authorAccountId: "b".repeat(64),
  authorName: "Aiko Tanaka",
  own: false,
  excerpt: "Shonan-Shinjuku line, 8:12",
  hasAttachments: false,
};

/** Draws what the strip hands the composer, as data a test can read. */
function Probe({ showing }: { showing: boolean }) {
  const strip = useReplyStrip({
    conversationKey: "space:channel",
    takesReplies: true,
    showing,
    inputRef: createRef<HTMLTextAreaElement>(),
  });
  const { context } = strip;
  return (
    <div
      data-waiting={strip.reply?.targetId ?? ""}
      data-shown={context === null ? "no" : "yes"}
      data-kind={context?.kind ?? ""}
      data-title={context?.title ?? ""}
      data-excerpt={context?.excerpt ?? ""}
      data-cancel={context?.cancelLabel ?? ""}
    >
      <span data-part="hint">{context?.hint}</span>
    </div>
  );
}

function strip(reply: ComposerReply | null, { showing = true, locale = "en" as "en" | "tr" } = {}): MarkupNode {
  waiting.reply = reply;
  const html = renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <Probe showing={showing} />
    </I18nProvider>,
  );
  const root = parseMarkup(html).children[0];
  expect(root).toBeDefined();
  return root;
}

describe("the reply strip", () => {
  it("names who is answered and quotes the start of their message", () => {
    const root = strip(AIKO);
    expect(root.attrs["data-shown"]).toBe("yes");
    expect(root.attrs["data-kind"]).toBe("reply");
    expect(root.attrs["data-title"]).toBe("Replying to Aiko Tanaka");
    expect(root.attrs["data-excerpt"]).toBe("Shonan-Shinjuku line, 8:12");
    expect(root.attrs["data-cancel"]).toBe("Cancel reply");
  });

  it("hints at Esc to cancel", () => {
    expect(textContent(strip(AIKO))).toContain("Esc");
    expect(textContent(strip(AIKO))).toContain("to cancel");
  });

  it("says a reply to the reader's own message is to yourself", () => {
    const root = strip({ ...AIKO, own: true, authorName: "" });
    expect(root.attrs["data-title"]).toBe("Replying to yourself");
  });

  it("stands in for the text of a message that is only files", () => {
    const root = strip({ ...AIKO, excerpt: "", hasAttachments: true });
    expect(root.attrs["data-excerpt"]).toBe("Attachment");
    // A message with neither says nothing of it.
    expect(strip({ ...AIKO, excerpt: "", hasAttachments: false }).attrs["data-excerpt"]).toBe("");
  });

  it("is not there without a reply", () => {
    const root = strip(null);
    expect(root.attrs["data-shown"]).toBe("no");
    expect(root.attrs["data-waiting"]).toBe("");
  });

  it("gives the strip up to an edit but keeps the reply waiting", () => {
    const root = strip(AIKO, { showing: false });
    expect(root.attrs["data-shown"]).toBe("no");
    expect(root.attrs["data-waiting"]).toBe(AIKO.targetId);
  });

  it("speaks Turkish", () => {
    const root = strip(AIKO, { locale: "tr" });
    expect(root.attrs["data-title"]).toBe("Aiko Tanaka ki\u015fisine yan\u0131t");
    expect(root.attrs["data-cancel"]).toBe("Yan\u0131t\u0131 iptal et");
    expect(strip({ ...AIKO, excerpt: "", hasAttachments: true }, { locale: "tr" }).attrs["data-excerpt"]).toBe("Ek");
  });
});
