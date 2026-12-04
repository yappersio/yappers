import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { parseMarkup, textContent, type MarkupNode } from "../../test/markup";

import { MentionEnvironmentProvider } from "./mentionEnvironment";
import type { LinkPreview } from "../../bridge/scopedMessageDto";

import { useMessageBody, type MessageBodyOptions } from "./useMessageBody";

const previews = vi.hoisted(() => ({ on: true }));

vi.mock("./linkPreviewsSettingsStore", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./linkPreviewsSettingsStore")>()),
  usePreviewsEnabled: () => previews.on,
}));

const ACCOUNT_ID = "a".repeat(64);
const INVITE = `yapinvite1:${"A".repeat(40)}`;

beforeEach(() => {
  previews.on = true;
});

function Probe({ text, options }: { text: string | null; options?: MessageBodyOptions }) {
  const parts = useMessageBody(text, ACCOUNT_ID, false, [], options);
  return (
    <div
      data-scope="probe"
      data-part="root"
      data-mentions-reader={parts.mentionsReader ? "" : undefined}
    >
      <div data-scope="probe" data-part="text">
        {parts.text}
      </div>
      <div data-scope="probe" data-part="body">
        {parts.body?.(null)}
      </div>
      <div data-scope="probe" data-part="embeds">
        {parts.embeds}
      </div>
    </div>
  );
}

function draw(
  text: string | null,
  names: readonly string[] = [],
  selfNames: readonly string[] = [],
  options?: MessageBodyOptions,
): string {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <MentionEnvironmentProvider names={names} selfNames={selfNames}>
          <Probe text={text} options={options} />
        </MentionEnvironmentProvider>
      </I18nProvider>
    </MemoryRouter>,
  );
}

function all(html: string, match: (node: MarkupNode) => boolean): MarkupNode[] {
  const found: MarkupNode[] = [];
  const visit = (node: MarkupNode) => {
    if (node.tag !== "#text" && match(node)) found.push(node);
    for (const child of node.children) visit(child);
  };
  visit(parseMarkup(html));
  return found;
}

const part = (html: string, scope: string, name: string) =>
  all(html, (node) => node.attrs["data-scope"] === scope && node.attrs["data-part"] === name);
const region = (html: string, name: string) => part(html, "probe", name)[0]!;
const embeds = (html: string) => part(html, "link-embed", "root");
const cards = (html: string) => part(html, "messages-invite", "root");

describe("a message with no text", () => {
  it("has no body and no embeds", () => {
    const html = draw(null);
    expect(part(html, "message-markup", "paragraph")).toHaveLength(0);
    expect(embeds(html)).toHaveLength(0);
    expect(cards(html)).toHaveLength(0);
  });
});

describe("a message's text", () => {
  it("is drawn as markup, links and all", () => {
    const html = draw("**bold** and https://example.com/page");
    expect(part(html, "message-markup", "bold")).toHaveLength(1);
    const [link] = part(html, "message-markup", "link");
    expect(link?.attrs["href"]).toBe("https://example.com/page");
  });

  it("is drawn without an embed for an address that asks for none", () => {
    expect(embeds(draw("see https://example.com/page"))).toHaveLength(0);
  });
});

describe("a message that is one Space link", () => {
  it("shows the card and no text, since the link says nothing the card does not", () => {
    const html = draw(INVITE);
    expect(cards(html)).toHaveLength(1);
    expect(textContent(region(html, "text"))).toBe("");
    expect(part(html, "message-markup", "paragraph")).toHaveLength(0);
  });

  it("keeps the words around a link, and a chip in place of the link", () => {
    const html = draw(`come and join ${INVITE} soon`);
    expect(cards(html)).toHaveLength(1);
    expect(textContent(region(html, "body"))).toContain("come and join");
    expect(part(html, "message-markup", "space-link")).toHaveLength(1);
  });
});

describe("embeds under a message", () => {
  it("are drawn for a YouTube address and a provider address, as paused cards", () => {
    const html = draw("https://youtu.be/dQw4w9WgXcQ https://vimeo.com/123456789");
    expect(embeds(html).map((embed) => embed.attrs["data-kind"])).toEqual(["youtube", "provider"]);
    expect(html).not.toContain("<iframe");
  });

  it("are none for an image, a media file or a trusted page: the sender's preview is the card", () => {
    const html = draw("https://cdn.example.com/a.png https://cdn.example.com/b.mp4 https://x.com/jack");
    expect(embeds(html)).toHaveLength(0);
    expect(part(html, "message-markup", "link")).toHaveLength(3);
  });

  it("are three at most", () => {
    const html = draw(
      ["dQw4w9WgXcQ", "dQw4w9WgXcR", "dQw4w9WgXcS", "dQw4w9WgXcT"]
        .map((id) => `https://youtu.be/${id}`).join(" "),
    );
    expect(embeds(html)).toHaveLength(3);
  });

  it("keep the paused posters while previews are off, with no picture and no frame", () => {
    previews.on = false;
    const html = draw("https://youtu.be/dQw4w9WgXcQ");
    expect(embeds(html).map((embed) => embed.attrs["data-kind"])).toEqual(["youtube"]);
    expect(html).not.toContain("<iframe");
    expect(part(html, "link-embed", "thumbnail")).toHaveLength(0);
  });

  it("are none for an address in code, in a spoiler or in angle brackets", () => {
    for (const text of [
      "`https://youtu.be/dQw4w9WgXcQ`",
      "||https://youtu.be/dQw4w9WgXcQ||",
      "<https://youtu.be/dQw4w9WgXcQ>",
    ]) {
      expect(embeds(draw(text)), text).toHaveLength(0);
    }
  });

  it("keep the card of an invitation when previews are off, which then only names the kind", () => {
    previews.on = false;
    const html = draw(INVITE);
    expect(cards(html)).toHaveLength(1);
    expect(cards(html)[0]?.attrs["data-tone"]).toBe("plain");
  });
});

describe("the sender's embedded link preview", () => {
  const PREVIEW: LinkPreview = {
    url: "https://example.com/story",
    title: "A story",
    description: "What it says",
    siteName: "Example",
    thumbnail: 1,
  };
  const picture = (index: number) => <i data-test="picture" data-index={index} />;
  const cardsOf = (html: string) => embeds(html).filter((embed) => embed.attrs["data-kind"] === "link");
  const pictures = (html: string) => all(html, (node) => node.attrs["data-test"] === "picture");

  it("is drawn as a card for an address the text links, with its picture inside", () => {
    const html = draw("read https://example.com/story now", [], [], {
      linkPreview: PREVIEW, renderThumbnail: picture,
    });
    expect(cardsOf(html)).toHaveLength(1);
    expect(textContent(part(html, "link-embed", "title")[0]!)).toBe("A story");
    expect(pictures(html).map((node) => node.attrs["data-index"])).toEqual(["1"]);
  });

  it("is drawn without a picture when the row has none to draw", () => {
    const withoutRenderer = draw("https://example.com/story", [], [], { linkPreview: PREVIEW });
    expect(cardsOf(withoutRenderer)).toHaveLength(1);
    expect(pictures(withoutRenderer)).toHaveLength(0);
    const nothing = draw("https://example.com/story", [], [], {
      linkPreview: PREVIEW, renderThumbnail: () => null,
    });
    expect(cardsOf(nothing)).toHaveLength(1);
    expect(pictures(nothing)).toHaveLength(0);
  });

  it("is dropped when its address is not a link of the text", () => {
    for (const text of [
      "no link at all",
      "https://example.com/other",
      "<https://example.com/story>",
      "`https://example.com/story`",
      "||https://example.com/story||",
    ]) {
      const html = draw(text, [], [], { linkPreview: PREVIEW, renderThumbnail: picture });
      expect(cardsOf(html), text).toHaveLength(0);
      expect(pictures(html), text).toHaveLength(0);
    }
  });

  it("matches the address as the browser reads it, never as a loose string", () => {
    const html = draw("https://EXAMPLE.com/story", [], [], { linkPreview: PREVIEW });
    expect(cardsOf(html)).toHaveLength(1);
    const prefix = draw("https://example.com/story/more", [], [], { linkPreview: PREVIEW });
    expect(cardsOf(prefix)).toHaveLength(0);
  });

  it("is hidden while the previews setting is off, picture and all", () => {
    previews.on = false;
    const html = draw("https://example.com/story", [], [], {
      linkPreview: PREVIEW, renderThumbnail: picture,
    });
    expect(cardsOf(html)).toHaveLength(0);
    expect(pictures(html)).toHaveLength(0);
    expect(part(html, "message-markup", "link")).toHaveLength(1);
  });

  it("is not drawn for a message with no preview", () => {
    expect(cardsOf(draw("https://example.com/story", [], [], { linkPreview: null }))).toHaveLength(0);
  });

  it("comes after an invitation card and before the frame embeds", () => {
    const html = draw(`${INVITE} https://youtu.be/dQw4w9WgXcQ https://example.com/story`, [], [], {
      linkPreview: PREVIEW,
    });
    const order = all(html, (node) => node.attrs["data-scope"] === "link-embed"
      && node.attrs["data-part"] === "root" || node.attrs["data-scope"] === "messages-invite"
      && node.attrs["data-part"] === "root");
    expect(order.map((node) => node.attrs["data-kind"] ?? "invite")).toEqual(["invite", "link", "youtube"]);
  });

  it("goes on the poster of a YouTube link instead of a second card", () => {
    const html = draw("https://youtu.be/dQw4w9WgXcQ", [], [], {
      linkPreview: { url: "https://youtu.be/dQw4w9WgXcQ", title: "A video", thumbnail: 0 },
      renderThumbnail: picture,
    });
    expect(embeds(html).map((embed) => embed.attrs["data-kind"])).toEqual(["youtube"]);
    expect(textContent(part(html, "link-embed", "title")[0]!)).toBe("A video");
    expect(pictures(html)).toHaveLength(1);
  });
});

describe("mentions", () => {
  it("draws a name the timeline knows as a pill, and says when it is the reader", () => {
    const html = draw("hi @Selin and @Mira", ["Selin", "Mira"], ["Selin"]);
    const pills = part(html, "message-markup", "mention");
    expect(pills.map((pill) => textContent(pill))).toEqual(["@Selin", "@Mira"]);
    expect(pills.map((pill) => pill.attrs["data-self"] !== undefined)).toEqual([true, false]);
    expect(region(html, "root").attrs["data-mentions-reader"]).toBeDefined();
  });

  it("does not say the reader is mentioned when someone else is", () => {
    const html = draw("hi @Mira", ["Selin", "Mira"], ["Selin"]);
    expect(part(html, "message-markup", "mention")).toHaveLength(1);
    expect(region(html, "root").attrs["data-mentions-reader"]).toBeUndefined();
  });

  it("draws an unknown name as plain text", () => {
    const html = draw("hi @Nobody", ["Selin"], ["Selin"]);
    expect(part(html, "message-markup", "mention")).toHaveLength(0);
    expect(textContent(region(html, "body"))).toBe("hi @Nobody");
  });

  it("has no pills outside a timeline", () => {
    const html = renderToStaticMarkup(
      <MemoryRouter>
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          <Probe text="hi @Selin" />
        </I18nProvider>
      </MemoryRouter>,
    );
    expect(part(html, "message-markup", "mention")).toHaveLength(0);
    expect(region(html, "root").attrs["data-mentions-reader"]).toBeUndefined();
  });
});
