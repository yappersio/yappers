// A bot's embeds and components (docs/design/bot-accounts.md): the bridge's strict shapes, the
// interaction state (one press at a time, the private answer, "didn't respond"), and the cards and
// buttons as each renders, with nothing remote loaded.

import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import {
  parseBotInteractionResponse,
  parseBotRich,
  type BotRich,
  type BotSelect,
} from "../../../bridge/scopedBotMessagesBridge";
import { parseScopedMessage } from "../../../bridge/scopedMessageDto";
import { I18nProvider } from "../../../i18n/I18nProvider";
import { deCatalog } from "../../../i18n/catalogs/de";
import { enCatalog } from "../../../i18n/catalogs/en";
import { esCatalog } from "../../../i18n/catalogs/es";
import { frCatalog } from "../../../i18n/catalogs/fr";
import { ptBrCatalog } from "../../../i18n/catalogs/pt-BR";
import { trCatalog } from "../../../i18n/catalogs/tr";

import {
  IDLE,
  MAX_EPHEMERALS,
  dismissEphemeral,
  embedEdge,
  fieldRows,
  finishPress,
  selectReady,
  startPress,
} from "./botInteractionModel";
import { BotCardBoundary, BotEmbedCard, BotRichView, SafeBotRichView } from "./BotRichView";

function render(node: React.ReactNode): string {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>{node}</I18nProvider>
    </MemoryRouter>,
  );
}

const RICH = {
  embeds: [
    {
      title: "Poll",
      description: "Pick **one**",
      url: "https://example.com/poll",
      color: { kind: "accent", index: 2 },
      fields: [
        { name: "Votes", value: "3", inline: true },
        { name: "Ends", value: "Soon", inline: true },
        { name: "Note", value: "Long text", inline: false },
      ],
      footer: "Poll bot",
      thumbnail: 0,
      timestampMs: 1_700_000_000_000,
    },
  ],
  rows: [
    {
      buttons: [
        { style: "primary", label: "Yes", customId: "vote:yes", disabled: false },
        { style: "danger", label: "Closed", customId: "vote:closed", disabled: true },
        { style: "link", label: "Docs", url: "https://example.com/docs", disabled: false },
      ],
    },
    {
      buttons: [],
      select: {
        customId: "vote:pick",
        options: [
          { label: "A", value: "a" },
          { label: "B", value: "b", description: "bee" },
          { label: "C", value: "c" },
        ],
        min: 1,
        max: 2,
        disabled: false,
      },
    },
  ],
};

describe("bot message shapes", () => {
  it("parses a card and its components, and refuses hostile or extra shapes", () => {
    const rich = parseBotRich(RICH);
    expect(rich.embeds[0].color).toEqual({ kind: "accent", index: 2 });
    expect(rich.rows[1].select?.max).toBe(2);
    const bad: unknown[] = [
      { ...RICH, extra: 1 },
      { ...RICH, rows: [{ buttons: [{ style: "link", label: "x", url: "file:///etc", disabled: false }] }] },
      { ...RICH, rows: [{ buttons: [{ style: "primary", label: "x", disabled: false }] }] },
      { ...RICH, rows: [{ buttons: [{ style: "rainbow", label: "x", customId: "x", disabled: false }] }] },
      { ...RICH, rows: [{ buttons: [], select: { ...RICH.rows[1].select, max: 9 } }] },
      { ...RICH, rows: [{ buttons: [], select: { ...RICH.rows[1].select, min: 3 } }] },
    ];
    for (const shape of bad) expect(() => parseBotRich(shape)).toThrow();
    // A hostile card is left out; its message and other parts stay.
    for (const embed of [
      { ...RICH.embeds[0], url: "javascript:alert(1)" },
      { ...RICH.embeds[0], color: { kind: "accent", index: 8 } },
      { ...RICH.embeds[0], color: { kind: "rgb", hex: "red" } },
    ]) {
      const parsed = parseBotRich({ ...RICH, embeds: [embed] });
      expect(parsed.embeds).toEqual([]);
      expect(parsed.rows).toHaveLength(2);
    }
  });

  it("parses each answer and only the closed codes", () => {
    expect(parseBotInteractionResponse({ kind: "ack" })).toEqual({ kind: "ack" });
    expect(parseBotInteractionResponse({ kind: "ephemeral", text: "hi", embeds: [] })).toEqual({
      kind: "ephemeral",
      text: "hi",
      embeds: [],
    });
    expect(parseBotInteractionResponse({ kind: "failed", code: "timeout" })).toEqual({ kind: "failed", code: "timeout" });
    expect(() => parseBotInteractionResponse({ kind: "failed", code: "teapot" })).toThrow();
    expect(() => parseBotInteractionResponse({ kind: "ack", text: "x" })).toThrow();
  });

  it("carries the card on a scoped message", () => {
    const message = parseScopedMessage({
      messageId: "11".repeat(32),
      createOperationId: "22".repeat(32),
      authorAccountId: "33".repeat(32),
      authorDeviceId: "44".repeat(32),
      createdAtMs: 1,
      edited: false,
      content: { kind: "available", text: "Poll", attachments: [], gif: null, gifInvalid: false, sticker: null },
      delivery: null,
      reactions: [],
      pinned: false,
      blockedAuthor: false,
      replyTo: null,
      review: null,
      newcomer: false,
      roleMention: false,
      botRich: RICH,
    });
    expect(message.botRich?.rows[0].buttons[0].customId).toBe("vote:yes");
  });
});

describe("bot interaction state", () => {
  it("keeps one press in flight, shows failures and private answers, and dismisses them", () => {
    const started = startPress(IDLE, "vote:yes");
    expect(started?.pending).toBe("vote:yes");
    expect(startPress(started!, "vote:no")).toBeNull();
    const failed = finishPress(started!, { kind: "failed", code: "timeout" });
    expect(failed).toMatchObject({ pending: null, failure: "timeout" });
    let state = failed;
    for (let index = 0; index < MAX_EPHEMERALS + 2; index += 1) {
      state = finishPress(startPress(state, "vote:yes")!, { kind: "ephemeral", text: `n${index}`, embeds: [] });
    }
    expect(state.failure).toBeNull();
    expect(state.ephemerals.map((note) => note.text)).toEqual(["n2", "n3", "n4"]);
    const dismissed = dismissEphemeral(state, state.ephemerals[0].id);
    expect(dismissed.ephemerals).toHaveLength(2);
    expect(finishPress(startPress(IDLE, "x")!, { kind: "ack" })).toMatchObject({ pending: null, failure: null });
  });

  it("checks a choice against the menu and lays out fields and colours", () => {
    const select = parseBotRich(RICH).rows[1].select as BotSelect;
    expect(selectReady(select, ["a"])).toBe(true);
    expect(selectReady(select, ["a", "b"])).toBe(true);
    expect(selectReady(select, [])).toBe(false);
    expect(selectReady(select, ["a", "b", "c"])).toBe(false);
    expect(selectReady(select, ["a", "a"])).toBe(false);
    expect(selectReady(select, ["z"])).toBe(false);
    expect(fieldRows(RICH.embeds[0].fields).map((row) => row.length)).toEqual([2, 1]);
    expect(embedEdge({ kind: "rgb", hex: "#abcdef" })).toBe("#abcdef");
    expect(embedEdge({ kind: "accent", index: 2 })).toBe("var(--hub-state-success)");
    expect(embedEdge(undefined)).toBeUndefined();
  });
});

describe("a bad embed time", () => {
  const late = [8.7e15, 18_446_744_073_709_551_615];

  it("drops only that card and keeps the message and its page", () => {
    for (const timestampMs of late) {
      const rich = parseBotRich({
        ...RICH,
        embeds: [{ ...RICH.embeds[0], timestampMs }, { title: "Kept", fields: [] }],
      });
      expect(rich.embeds.map((embed) => embed.title)).toEqual(["Kept"]);
      expect(rich.rows).toHaveLength(2);
      const message = parseScopedMessage({
        messageId: "11".repeat(32),
        createOperationId: "22".repeat(32),
        authorAccountId: "33".repeat(32),
        authorDeviceId: "44".repeat(32),
        createdAtMs: 1,
        edited: false,
        content: { kind: "available", text: "Poll", attachments: [], gif: null, gifInvalid: false, sticker: null },
        delivery: null,
        reactions: [],
        pinned: false,
        blockedAuthor: false,
        replyTo: null,
        review: null,
        newcomer: false,
        roleMention: false,
        botRich: { ...RICH, embeds: [{ ...RICH.embeds[0], timestampMs }] },
      });
      expect(message.content.kind).toBe("available");
      expect(message.botRich?.embeds).toEqual([]);
      // Even a whole card set that does not read leaves the message.
      const broken = parseScopedMessage({
        ...{
          messageId: "11".repeat(32),
          createOperationId: "22".repeat(32),
          authorAccountId: "33".repeat(32),
          authorDeviceId: "44".repeat(32),
          createdAtMs: 1,
          edited: false,
          content: { kind: "available", text: "Poll", attachments: [], gif: null, gifInvalid: false, sticker: null },
          delivery: null,
          reactions: [],
          pinned: false,
          blockedAuthor: false,
          replyTo: null,
          review: null,
          newcomer: false,
          roleMention: false,
        },
        botRich: { embeds: "nope", rows: [] },
      });
      expect(broken.botRich).toBeUndefined();
    }
  });

  it("never throws while drawing, and a card that does throw shows one line", () => {
    for (const timestampMs of late) {
      const html = render(
        <BotEmbedCard embed={{ title: "Late", fields: [], timestampMs }} accountId={"55".repeat(32)} />,
      );
      expect(html).toContain("Late");
      expect(html).not.toContain("<time");
    }
    // A render error inside a card turns that card into one line (a static render has no
    // boundaries, so the boundary's two steps run by hand).
    expect(BotCardBoundary.getDerivedStateFromError()).toEqual({ failed: true });
    const boundary = new BotCardBoundary({ fallback: "Couldn't show this card.", children: null });
    boundary.state = { failed: true };
    const broken = render(<>{boundary.render()}</>);
    expect(render(<SafeBotRichView rich={{ embeds: [], rows: [] }} botName="B" accountId={"55".repeat(32)} spaceId={"66".repeat(32)} channelId={"77".repeat(32)} createOperationId={"22".repeat(32)} live />)).toContain('data-part="rich"');
    expect(broken).toContain("Couldn&#x27;t show this card.");
  });
});

describe("bot card and buttons", () => {
  const rich: BotRich = parseBotRich(RICH);
  const view = (extra: Partial<Parameters<typeof BotRichView>[0]> = {}) =>
    render(
      <BotRichView
        rich={rich}
        botName="Pollster"
        accountId={"55".repeat(32)}
        spaceId={"66".repeat(32)}
        channelId={"77".repeat(32)}
        createOperationId={"22".repeat(32)}
        live
        renderThumbnail={(index) => <span data-test-thumbnail={index}>thumb</span>}
        {...extra}
      />,
    );

  it("draws the card's parts and never loads anything remote", () => {
    const html = view();
    expect(html).toContain('data-part="embed"');
    expect(html).toContain("--bot-embed-edge:var(--hub-state-success)");
    expect(html).toContain('aria-label="Open link: https://example.com/poll"');
    expect(html).toMatch(/<strong[^>]*>one<\/strong>/u);
    expect(html).toContain('data-columns="2"');
    expect(html).toContain('data-test-thumbnail="0"');
    expect(html).toContain("Poll bot");
    expect(html).toContain("<time");
    expect(html).not.toMatch(/<img[^>]+src="https?:/u);
    expect(html).not.toMatch(/<iframe/u);
    expect(html).toContain('aria-label="Actions from Pollster"');
  });

  it("draws disabled and pending buttons and a multiple choice menu", () => {
    const html = view();
    expect(html).toContain('aria-disabled="true" data-bot-style="danger"');
    expect(html).toContain("Pick 1 to 2");
    const pending = view({ initialState: { ...IDLE, pending: "vote:yes" } });
    expect(pending).toMatch(/data-state="busy"/u);
    expect(pending).toContain("Waiting for the bot");
  });

  it("says when the bot didn't respond and shows a private answer only as such", () => {
    expect(view({ initialState: { ...IDLE, failure: "timeout" } })).toContain("Pollster didn&#x27;t respond");
    expect(view({ initialState: { ...IDLE, failure: "host_unavailable" } })).toContain(
      "Pollster isn&#x27;t available right now.",
    );
    const answered = view({
      initialState: { ...IDLE, ephemerals: [{ id: 1, text: "Only for you", embeds: [] }], next: 2 },
    });
    expect(answered).toContain("Only you can see this");
    expect(answered).toContain("Only for you");
    expect(answered).toContain("Dismiss");
  });

  it("has every string in six languages", () => {
    const keys = Object.keys(enCatalog.botMessages).sort();
    for (const catalog of [trCatalog, deCatalog, esCatalog, frCatalog, ptBrCatalog]) {
      expect(Object.keys(catalog.botMessages).sort()).toEqual(keys);
      expect(Object.keys(catalog.botMessages.failed).sort()).toEqual(Object.keys(enCatalog.botMessages.failed).sort());
      expect(catalog.botMessages.noResponse("Bot")).toContain("Bot");
    }
  });
});
