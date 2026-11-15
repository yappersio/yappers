import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { parseMarkup, textContent, type MarkupNode } from "../../test/markup";

import { MentionEnvironmentProvider } from "./mentionEnvironment";
import { useMessageBody } from "./useMessageBody";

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

function Probe({ text }: { text: string | null }) {
  const parts = useMessageBody(text, ACCOUNT_ID);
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
): string {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <MentionEnvironmentProvider names={names} selfNames={selfNames}>
          <Probe text={text} />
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
  it("are drawn for an image, a video and a direct video address", () => {
    const html = draw(
      "https://cdn.example.com/a.png https://youtu.be/dQw4w9WgXcQ https://cdn.example.com/b.mp4",
    );
    const kinds = embeds(html).map((embed) => embed.attrs["data-kind"]);
    expect(kinds).toEqual(["image", "youtube", "video"]);
  });

  it("are drawn for a trusted page as a title-and-poster card (#147)", () => {
    const html = draw("see https://x.com/jack");
    expect(embeds(html)).toHaveLength(1);
    expect(embeds(html)[0]?.attrs["data-kind"]).toBe("link");
  });

  it("are three at most", () => {
    const html = draw(
      [1, 2, 3, 4, 5].map((index) => `https://cdn.example.com/${index}.png`).join(" "),
    );
    expect(embeds(html)).toHaveLength(3);
  });

  it("are none while previews are off, and the address stays a link", () => {
    previews.on = false;
    const html = draw("look https://cdn.example.com/a.png and https://x.com/jack");
    expect(embeds(html)).toHaveLength(0);
    expect(part(html, "message-markup", "link")).toHaveLength(2);
  });

  it("keeps paused provider and direct media posters while preview fetches are off", () => {
    previews.on = false;
    const html = draw("https://youtu.be/dQw4w9WgXcQ https://cdn.example.com/audio.mp3");
    expect(embeds(html).map((embed) => embed.attrs["data-kind"])).toEqual(["youtube", "audio"]);
    expect(html).not.toContain("<iframe");
    expect(html).not.toContain("<audio");
    expect(html).not.toContain("poster-image");
  });

  it("are none for an address in code, in a spoiler or in angle brackets", () => {
    for (const text of [
      "`https://cdn.example.com/a.png`",
      "||https://cdn.example.com/a.png||",
      "<https://cdn.example.com/a.png>",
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
