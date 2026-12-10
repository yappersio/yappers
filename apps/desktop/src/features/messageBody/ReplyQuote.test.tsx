import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { ConversationReplySnapshot } from "../../bridge/backend";
import type { ScopedMessageReply } from "../../bridge/scopedMessageDto";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, parseMarkup, textContent, type MarkupNode } from "../../test/markup";
import type { ScopedAuthorNaming } from "../scopedSpaces/scopedTimelineAdapter";

import { SpaceReplyJumpProvider, type SpaceReplyJump } from "./replyJump";
import {
  DmReplyQuote,
  dmJumpNotice,
  ReplyQuoteView,
  SpaceReplyQuote,
  spaceJumpNotice,
} from "./ReplyQuote";
import type { ReplyQuoteFacts } from "./replyQuoteModel";

const ME = "a".repeat(64);
const THEM = "b".repeat(64);

function html(node: React.ReactElement, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      {node}
    </I18nProvider>,
  );
}

function all(markup: string, match: (node: MarkupNode) => boolean): MarkupNode[] {
  const found: MarkupNode[] = [];
  const visit = (node: MarkupNode) => {
    if (node.tag !== "#text" && match(node)) found.push(node);
    for (const child of node.children) visit(child);
  };
  visit(parseMarkup(markup));
  return found;
}

const part = (markup: string, name: string) =>
  all(
    markup,
    (node) => node.attrs["data-scope"] === "reply-quote" && node.attrs["data-part"] === name,
  );

type Available = Extract<ReplyQuoteFacts, { state: "available" }>;

const available = (patch: Partial<Available> = {}): ReplyQuoteFacts => ({
  state: "available",
  authorAccountId: THEM,
  authorName: "Mira",
  excerpt: "hello there",
  hasAttachments: false,
  expression: null,
  ...patch,
});

describe("the quote as it draws each state", () => {
  it("shows the author, the line, and a button that goes to the message", () => {
    const markup = html(<ReplyQuoteView facts={available()} onJump={() => {}} busy={false} />);
    const button = byRole(markup, "button", "Reply to Mira: hello there. Go to the message.");
    expect(button).not.toBeNull();
    expect(button?.attrs["data-state"]).toBe("available");
    expect(textContent(part(markup, "name")[0]!)).toBe("Mira");
    expect(textContent(part(markup, "excerpt")[0]!)).toBe("hello there");
    expect(part(markup, "excerpt")[0]?.attrs["dir"]).toBe("auto");
  });

  it("only reads where there is no jump to make", () => {
    const markup = html(<ReplyQuoteView facts={available()} onJump={null} busy={false} />);
    expect(byRole(markup, "button")).toBeNull();
    expect(all(markup, (node) => node.attrs["data-state"] === "available")).toHaveLength(1);
    expect(textContent(part(markup, "excerpt")[0]!)).toBe("hello there");
  });

  it("marks the button busy while a jump runs", () => {
    const markup = html(<ReplyQuoteView facts={available()} onJump={() => {}} busy />);
    expect(byRole(markup, "button")?.attrs["aria-busy"]).toBe("true");
  });

  it("says 'Attachment' for a message of files alone, and shows the clip beside a line", () => {
    const only = html(
      <ReplyQuoteView
        facts={available({ excerpt: "", hasAttachments: true })}
        onJump={() => {}}
        busy={false}
      />,
    );
    expect(textContent(part(only, "excerpt")[0]!)).toBe("Attachment");
    expect(part(only, "attachment")).toHaveLength(0);
    const both = html(
      <ReplyQuoteView facts={available({ hasAttachments: true })} onJump={() => {}} busy={false} />,
    );
    expect(part(both, "attachment")).toHaveLength(1);
    expect(part(both, "attachment")[0]?.attrs["aria-hidden"]).toBe("true");
  });

  it("says 'Message' for a line with no text and no files", () => {
    const markup = html(
      <ReplyQuoteView facts={available({ excerpt: "" })} onJump={() => {}} busy={false} />,
    );
    expect(textContent(part(markup, "excerpt")[0]!)).toBe("Message");
    expect(part(markup, "excerpt")[0]?.attrs["data-empty"]).toBeDefined();
  });

  it("says a deleted message is deleted, with nothing to press", () => {
    const markup = html(
      <ReplyQuoteView facts={{ state: "deleted" }} onJump={() => {}} busy={false} />,
    );
    expect(byRole(markup, "button")).toBeNull();
    expect(textContent(part(markup, "note")[0]!)).toBe("Original message was deleted");
    expect(part(markup, "root")[0]?.attrs["data-state"]).toBe("deleted");
  });

  it("says a message this device does not hold is not available, with nothing to press", () => {
    const markup = html(<ReplyQuoteView facts={{ state: "missing" }} onJump={null} busy={false} />);
    expect(byRole(markup, "button")).toBeNull();
    expect(textContent(part(markup, "note")[0]!)).toBe("Original message unavailable");
  });

  it("colours the name by the author, and marks the name as user text", () => {
    const markup = html(
      <ReplyQuoteView
        facts={available({ authorName: "\u{131}\u{15f}\u{131}l" })}
        color="#336699"
        onJump={null}
        busy={false}
      />,
    );
    expect(part(markup, "root")[0]?.attrs["style"]).toBe("--person-color:#336699");
    expect(part(markup, "name")[0]?.attrs["data-user-text"]).toBe("");
  });

  it("speaks Turkish when the reader does", () => {
    const deleted = html(
      <ReplyQuoteView facts={{ state: "deleted" }} onJump={null} busy={false} />,
      "tr",
    );
    expect(textContent(part(deleted, "note")[0]!)).toBe("As\u{131}l mesaj silindi");
    const attachment = html(
      <ReplyQuoteView
        facts={available({ excerpt: "", hasAttachments: true })}
        onJump={null}
        busy={false}
      />,
      "tr",
    );
    expect(textContent(part(attachment, "excerpt")[0]!)).toBe("Ek");
  });
});

describe("what a jump that did not land tells the reader", () => {
  it("says nothing for a jump that landed or was overtaken", () => {
    expect(spaceJumpNotice("loaded")).toBeNull();
    expect(spaceJumpNotice("stale")).toBeNull();
    expect(dmJumpNotice("shown")).toBeNull();
    expect(dmJumpNotice("stale")).toBeNull();
  });

  it("offers to keep loading when the message is further back than one attempt reads", () => {
    expect(spaceJumpNotice("notLoaded")).toEqual({ kind: "further" });
  });

  it("says the message is gone, or that the jump failed", () => {
    expect(spaceJumpNotice("missing")).toEqual({ kind: "missing" });
    expect(spaceJumpNotice("failed")).toEqual({ kind: "failed" });
    expect(dmJumpNotice("missing")).toEqual({ kind: "missing" });
    expect(dmJumpNotice("failed")).toEqual({ kind: "failed" });
  });
});

describe("the quote above a Space reply", () => {
  const naming: ScopedAuthorNaming = {
    localAccountId: ME,
    localName: null,
    youLabel: "You",
    contacts: [],
    memberNames: new Map([[THEM, "Mira Kaya"]]),
  };

  function reply(patch: Partial<ScopedMessageReply> = {}): ScopedMessageReply {
    return {
      targetOperationId: "o".repeat(64),
      state: "available",
      authorAccountId: THEM,
      authorDisplayName: "Mira",
      excerpt: "**hello** there",
      hasAttachments: false,
      mentionsReader: false,
      ...patch,
    };
  }

  const draw = (patch: Partial<ScopedMessageReply> = {}, jump: SpaceReplyJump | null = vi.fn()) =>
    html(
      <SpaceReplyJumpProvider value={jump}>
        <SpaceReplyQuote reply={reply(patch)} naming={naming} spaceId="s1" channelId="c1" />
      </SpaceReplyJumpProvider>,
    );

  it("names the author by the channel's naming and reads the line without its marks", () => {
    const markup = draw();
    const name = "Reply to Mira Kaya: hello there. Go to the message.";
    expect(byRole(markup, "button", name)).not.toBeNull();
  });

  it("names the reader 'You' for their own message", () => {
    const markup = draw({ authorAccountId: ME });
    expect(textContent(part(markup, "name")[0]!)).toBe("You");
  });

  it("can be pressed only where the scene provides the jump", () => {
    expect(byRole(draw({}, vi.fn()), "button")).not.toBeNull();
    expect(byRole(draw({}, null), "button")).toBeNull();
  });

  it("cannot be pressed for a message that is deleted or not held", () => {
    for (const state of ["deleted", "missing"] as const) {
      const markup = draw({ state }, vi.fn());
      expect(byRole(markup, "button"), state).toBeNull();
      expect(part(markup, "root")[0]?.attrs["data-state"], state).toBe(state);
    }
  });
});

describe("the quote above a direct-message reply", () => {
  const names = { accountId: ME, selfName: "Selin", peerName: "Mira" };

  function reply(patch: Partial<ConversationReplySnapshot> = {}): ConversationReplySnapshot {
    return {
      deliveryId: "d".repeat(64),
      state: "available",
      authorAccountId: THEM,
      excerpt: "see you at 6",
      mentionsReader: false,
      ...patch,
    };
  }

  const draw = (patch: Partial<ConversationReplySnapshot> = {}) =>
    html(<DmReplyQuote reply={reply(patch)} names={names} peerAccountId={THEM} />);

  it("names the author and can be pressed", () => {
    const markup = draw();
    const name = "Reply to Mira: see you at 6. Go to the message.";
    expect(byRole(markup, "button", name)).not.toBeNull();
  });

  it("names the reader by their own name", () => {
    expect(textContent(part(draw({ authorAccountId: ME }), "name")[0]!)).toBe("Selin");
  });

  it("says a message this device does not hold is not available, with nothing to press", () => {
    const markup = draw({ state: "missing", authorAccountId: null, excerpt: null });
    expect(byRole(markup, "button")).toBeNull();
    expect(textContent(part(markup, "note")[0]!)).toBe("Original message unavailable");
  });
});
