import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, parseMarkup, textContent, type MarkupNode } from "../../test/markup";

import { embedFor, VIDEO_WRAPPER_ORIGIN, YOUTUBE_EMBED_ORIGIN, type EmbedPlan } from "./embedModel";
import { ProviderEmbedView } from "./ProviderEmbed";

const VIDEO = "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=42";

function plan<Kind extends EmbedPlan["kind"]>(address: string, kind: Kind) {
  const made = embedFor(address);
  if (made === null || made.kind !== kind) throw new Error(`no ${kind} plan for ${address}`);
  return made as Extract<EmbedPlan, { kind: Kind }>;
}

function draw(node: React.ReactElement, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      {node}
    </I18nProvider>,
  );
}

function all(html: string, match: (node: MarkupNode) => boolean): MarkupNode[] {
  const found: MarkupNode[] = [];
  const visit = (node: MarkupNode) => {
    if (node.tag !== "#text" && match(node)) found.push(node);
    node.children.forEach(visit);
  };
  visit(parseMarkup(html));
  return found;
}

const part = (html: string, name: string) =>
  all(
    html,
    (node) => node.attrs["data-scope"] === "link-embed" && node.attrs["data-part"] === name,
  );

describe("a YouTube card", () => {
  const view = (playing: boolean) =>
    draw(
      <ProviderEmbedView
        plan={plan(VIDEO, "youtube")}
        playing={playing}
        onPlay={() => {}}
        onStop={() => {}}
        onOpenLink={() => {}}
      />,
    );

  it("loads nothing from YouTube until the reader presses play", () => {
    const html = view(false);
    expect(all(html, (node) => node.tag === "iframe")).toHaveLength(0);
    // No attribute of the card holds a YouTube address, so the page has nothing to fetch.
    const youtube = /^(https?:)?[/][/][^ ]*(youtube|youtu[.]be)/iu;
    const addresses = all(html, (node) =>
      Object.values(node.attrs).some((value) => youtube.test(value)),
    );
    expect(addresses).toHaveLength(0);
    expect(part(html, "root")[0]?.attrs["data-state"]).toBe("card");
    expect(byRole(html, "button", "Play video")).not.toBeNull();
    expect(textContent(part(html, "title")[0]!)).toBe("YouTube player");
  });

  it("offers to open the video on YouTube in the browser, before and while it plays", () => {
    expect(byRole(view(false), "button", "Open in browser")).not.toBeNull();
    expect(byRole(view(true), "button", "Open in browser")).not.toBeNull();
  });

  it("mounts the privacy-enhanced player directly, sandboxed, only once it is playing", () => {
    const html = view(true);
    const [frame] = all(html, (node) => node.tag === "iframe");
    expect(part(html, "root")[0]?.attrs["data-state"]).toBe("playing");
    const source = frame?.attrs["src"] ?? "";
    expect(source.startsWith(`${YOUTUBE_EMBED_ORIGIN}/embed/dQw4w9WgXcQ?`)).toBe(true);
    expect(new URL(source).searchParams.get("autoplay")).toBe("1");
    expect(new URL(source).searchParams.get("start")).toBe("42");
    expect(frame?.attrs["referrerPolicy"]).toBe("strict-origin-when-cross-origin");
    expect(frame?.attrs["aria-label"]).toBe("YouTube player");
    const sandbox = (frame?.attrs["sandbox"] ?? "").split(" ").sort();
    expect(sandbox).toEqual(["allow-presentation", "allow-same-origin", "allow-scripts"]);
    expect(byRole(html, "button", "Stop")).not.toBeNull();
    expect(byRole(html, "button", "Play video")).toBeNull();
  });

  it("plays through the yappers.io wrapper page when it is asked to (Apple webviews)", () => {
    const html = draw(
      <ProviderEmbedView plan={plan(VIDEO, "youtube")} playing wrapper
        onPlay={() => {}} onStop={() => {}} onOpenLink={() => {}} />,
    );
    const [frame] = all(html, (node) => node.tag === "iframe");
    const source = frame?.attrs["src"] ?? "";
    expect(source.startsWith(`${VIDEO_WRAPPER_ORIGIN}/embed/video/?p=youtube&id=dQw4w9WgXcQ`)).toBe(true);
    expect(new URL(source).searchParams.get("start")).toBe("42");
  });

  it("never lets the player open windows, forms or top navigation", () => {
    const [frame] = all(view(true), (node) => node.tag === "iframe");
    const sandbox = frame?.attrs["sandbox"] ?? "";
    const forbidden = ["allow-popups", "allow-forms", "allow-top-navigation", "allow-modals"];
    for (const permission of forbidden) {
      expect(sandbox, permission).not.toContain(permission);
    }
  });

  it("speaks Turkish", () => {
    const html = draw(
      <ProviderEmbedView
        plan={plan(VIDEO, "youtube")}
        playing={false}
        onPlay={() => {}}
        onStop={() => {}}
        onOpenLink={() => {}}
      />,
      "tr",
    );
    expect(byRole(html, "button", "Videoyu oynat")).not.toBeNull();
    expect(html).not.toContain("Play video");
  });
});

describe("additional provider cards", () => {
  it("loads Spotify only on its Load player control, with its playback limitation explained", () => {
    const spotify = plan("https://open.spotify.com/track/1234567890123456789012", "provider");
    const html = draw(<ProviderEmbedView plan={spotify} playing={false}
      onPlay={() => {}} onStop={() => {}} onOpenLink={() => {}} />);
    expect(byRole(html, "button", "Load Spotify player")).not.toBeNull();
    expect(all(html, (node) => node.tag === "iframe")).toHaveLength(0);
    expect(html).toContain("Spotify requires Play inside its player");
    const loaded = draw(<ProviderEmbedView plan={spotify} playing
      onPlay={() => {}} onStop={() => {}} onOpenLink={() => {}} />);
    expect(all(loaded, (node) => node.tag === "iframe")).toHaveLength(1);
  });

  it("keeps Twitch unavailable under a custom native origin with a working browser action", () => {
    const html = draw(<ProviderEmbedView plan={plan("https://twitch.tv/example", "provider")}
      origin="tauri://localhost" playing onPlay={() => {}} onStop={() => {}} onOpenLink={() => {}} />);
    expect(all(html, (node) => node.tag === "iframe")).toHaveLength(0);
    expect(byRole(html, "button", "Open in browser")).not.toBeNull();
    expect(textContent(part(html, "note")[0]!)).toContain("Twitch can't play here");
  });

  it("shows the sender's preview title as inert text and its picture behind the play button", () => {
    const html = draw(<ProviderEmbedView plan={plan(VIDEO, "youtube")} playing={false}
      poster={{ title: "<script>attack()</script>", thumbnailNode: <b data-test="picture">p</b> }}
      onPlay={() => {}} onStop={() => {}} onOpenLink={() => {}} />);
    expect(html).not.toContain("<script>");
    expect(textContent(part(html, "title")[0]!)).toBe("<script>attack()</script>");
    const [thumbnail] = part(html, "thumbnail");
    expect(thumbnail?.attrs["inert"]).toBeDefined();
    expect(all(html, (node) => node.attrs["data-test"] === "picture")).toHaveLength(1);
    // The picture sits beside the play button, never inside it.
    const [picture] = all(html, (node) => node.attrs["data-test"] === "picture");
    for (let node = picture?.parent ?? null; node !== null; node = node.parent) {
      expect(node.tag).not.toBe("button");
    }
  });
});
