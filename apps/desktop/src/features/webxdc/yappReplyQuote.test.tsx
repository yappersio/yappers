import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ConversationReplySnapshot } from "../../bridge/backend";
import type { WebxdcInstance } from "../../bridge/webxdcBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, parseMarkup, textContent, type MarkupNode } from "../../test/markup";
import { composerReplies } from "../composer/replyStore";
import { DmReplyQuote, ReplyQuoteView } from "../messageBody/ReplyQuote";
import { bringBackComposerKey, bringBackThrottle, type BringBackTarget } from "./yappBringBack";
import { bringBackMenuEntry, useBringBack } from "./yappBringBackUi";
import { openQuotedYapp, QUOTE_OPEN_SETTLE_MS } from "./YappReplyQuote";
import { takePendingOpen, webxdcStore } from "./webxdcStore";

// Static rendering reads a zustand store's initial state; these tests set the live one.
vi.mock("zustand", async (original) => ({
  ...(await original<typeof import("zustand")>()),
  useStore: (api: { getState(): unknown }, selector: (state: unknown) => unknown) => selector(api.getState()),
}));

const ME = "a".repeat(64);
const PEER = "b".repeat(64);
const DELIVERY = "d".repeat(32);

const instance: WebxdcInstance = {
  instance: "1".repeat(32), peerAccountId: PEER, createdBy: PEER, context: "dm", manifestName: "Chess", iconHash: null,
  bundleHash: "h".repeat(64), deliveryId: DELIVERY, bundleContentId: "c".repeat(64), bundleFileName: "chess.xdc",
  bundleBytes: 1000, lastSerial: 0, lastSeenSerial: 0, summary: null, needsNewer: false,
};

const reply: ConversationReplySnapshot = {
  deliveryId: DELIVERY, state: "available", authorAccountId: PEER, excerpt: null, mentionsReader: false,
} as ConversationReplySnapshot;

function html(node: React.ReactElement): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>{node}</I18nProvider>,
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

const names = { accountId: ME, selfName: "Me", peerName: "Mira" };
const drawDm = () => html(<DmReplyQuote reply={reply} names={names} peerAccountId={PEER} />);

function holdInstance(patch: Partial<WebxdcInstance> = {}, available: boolean | null = true): void {
  webxdcStore.setState({ available, instances: new Map([[PEER, [{ ...instance, ...patch }]]]), runner: null, pendingOpen: null });
}

beforeEach(() => holdInstance());
afterEach(() => {
  webxdcStore.setState({ available: null, instances: new Map(), runner: null, pendingOpen: null });
  bringBackThrottle.store.setState({ last: {} });
  vi.useRealTimers();
});

describe("a reply to a Yapp's message", () => {
  it("quotes it as the Yapp's card: its name and Open, in one button", () => {
    const markup = drawDm();
    const button = byRole(markup, "button", "Open Chess");
    expect(button).not.toBeNull();
    expect(button?.attrs["data-yapp"]).toBe("");
    const name = all(markup, (node) => node.attrs["data-part"] === "name")[0]!;
    expect(textContent(name)).toBe("Chess");
    const open = all(markup, (node) => node.attrs["data-part"] === "excerpt")[0]!;
    expect(textContent(open)).toBe("Open");
    expect(all(markup, (node) => node.attrs["data-scope"] === "webxdc-icon")).toHaveLength(1);
  });

  it("keeps the ordinary quote when the host holds no such instance", () => {
    webxdcStore.setState({ instances: new Map() });
    const markup = drawDm();
    expect(all(markup, (node) => node.attrs["data-yapp"] !== undefined)).toHaveLength(0);
    expect(byRole(markup, "button", "Open Chess")).toBeNull();
  });

  it("keeps the ordinary quote for a Yapp that needs a newer Yappers or cannot run here", () => {
    holdInstance({ needsNewer: true });
    expect(all(drawDm(), (node) => node.attrs["data-yapp"] !== undefined)).toHaveLength(0);
    holdInstance({}, false);
    expect(all(drawDm(), (node) => node.attrs["data-yapp"] !== undefined)).toHaveLength(0);
    holdInstance({}, null);
    expect(all(drawDm(), (node) => node.attrs["data-yapp"] !== undefined)).toHaveLength(0);
  });

  it("leaves a deleted or missing original alone", () => {
    const markup = html(<DmReplyQuote reply={{ ...reply, state: "missing" } as ConversationReplySnapshot} names={names} peerAccountId={PEER} />);
    expect(all(markup, (node) => node.attrs["data-yapp"] !== undefined)).toHaveLength(0);
  });

  it("draws the card from the shared view for every reader (Space quotes use the same one)", () => {
    const markup = html(
      <ReplyQuoteView
        facts={{ state: "available", authorAccountId: PEER, authorName: "Mira", excerpt: "", hasAttachments: true, expression: null }}
        onJump={() => {}}
        busy={false}
        yapp={{ quote: { instance, name: "Chess" }, onOpen: () => {} }}
      />,
    );
    expect(byRole(markup, "button", "Open Chess")).not.toBeNull();
  });
});

describe("opening the quoted Yapp", () => {
  it("asks the instance's own card to open it and scrolls only while that card is not on screen", () => {
    vi.useFakeTimers();
    const scroll = vi.fn();
    openQuotedYapp(instance.instance, scroll);
    expect(webxdcStore.getState().pendingOpen?.instance).toBe(instance.instance);
    vi.advanceTimersByTime(QUOTE_OPEN_SETTLE_MS + 1);
    expect(scroll).toHaveBeenCalledTimes(1);
  });

  it("does not scroll when the card on screen took the open", () => {
    vi.useFakeTimers();
    const scroll = vi.fn();
    openQuotedYapp(instance.instance, scroll);
    expect(takePendingOpen(instance.instance)).toBe(true);
    vi.advanceTimersByTime(QUOTE_OPEN_SETTLE_MS + 1);
    expect(scroll).not.toHaveBeenCalled();
  });

  it("does nothing for a Yapp that is already open", () => {
    vi.useFakeTimers();
    const scroll = vi.fn();
    webxdcStore.setState({ runner: { instance } as never });
    openQuotedYapp(instance.instance, scroll);
    vi.advanceTimersByTime(QUOTE_OPEN_SETTLE_MS + 1);
    expect(webxdcStore.getState().pendingOpen).toBeNull();
    expect(scroll).not.toHaveBeenCalled();
  });
});

describe("whether Bring back to chat can be pressed", () => {
  const target: BringBackTarget = {
    kind: "dm", accountId: ME, peerAccountId: PEER, deliveryId: DELIVERY, instance: instance.instance, name: "Chess",
    authorAccountId: PEER, authorName: "Mira",
  };
  const entryOf = () => {
    let entry: ReturnType<typeof bringBackMenuEntry> = null;
    function Probe() {
      entry = bringBackMenuEntry(useBringBack(target), "Bring back to chat");
      return null;
    }
    html(<Probe />);
    return entry as unknown as { disabled?: boolean; description?: string; label: string } | null;
  };

  it("is disabled, saying why, where the chat's composer does not take messages (no permission)", () => {
    const entry = entryOf();
    expect(entry).toMatchObject({ label: "Bring back to chat", disabled: true, description: "You can't post in this chat right now" });
  });

  it("is enabled where the composer is writable", () => {
    const detach = composerReplies.attach(bringBackComposerKey(target));
    try {
      const entry = entryOf();
      expect(entry?.disabled).toBe(false);
      expect(entry?.description).toBeUndefined();
    } finally {
      detach();
    }
  });

  it("is disabled for the minute after a bring-back, saying how long", () => {
    const detach = composerReplies.attach(bringBackComposerKey(target));
    try {
      bringBackThrottle.reserve(ME, instance.instance, Date.now());
      const entry = entryOf();
      expect(entry?.disabled).toBe(true);
      expect(entry?.description).toMatch(/^Brought back a moment ago\. Try again in \d+ s$/u);
    } finally {
      detach();
    }
  });

  it("is not offered where there is no Yapp message", () => {
    let entry: unknown = "unset";
    function Probe() {
      entry = bringBackMenuEntry(useBringBack(null), "x");
      return null;
    }
    html(<Probe />);
    expect(entry).toBeNull();
  });
});
