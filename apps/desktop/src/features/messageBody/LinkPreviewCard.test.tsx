import { isValidElement, type ReactElement, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { LinkPreview } from "../../bridge/scopedMessageDto";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, parseMarkup, textContent, type MarkupNode } from "../../test/markup";

import { LinkPreviewCard } from "./LinkPreviewCard";

// The card only reads two strings from the catalog; a test that presses it calls the component as
// a function and walks the element tree it returns (there is no DOM here).
vi.mock("../../i18n/I18nProvider", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../i18n/I18nProvider")>()),
  useI18n: () => ({
    messages: {
      messageBody: { embed: { openLink: (title: string) => `Open ${title}`, openInBrowser: "Open in browser" } },
    },
  }),
}));

/** Every element in `node`'s tree that has a click handler. */
function pressables(node: ReactNode, found: ReactElement<{ onClick?: () => void }>[] = []) {
  if (Array.isArray(node)) {
    node.forEach((child) => pressables(child, found));
  } else if (isValidElement<{ onClick?: () => void; children?: ReactNode }>(node)) {
    if (typeof node.props.onClick === "function") found.push(node as ReactElement<{ onClick?: () => void }>);
    pressables(node.props.children, found);
  }
  return found;
}

function draw(preview: LinkPreview, onOpenLink = vi.fn(), thumbnailNode?: React.ReactNode) {
  const html = renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <LinkPreviewCard preview={preview} thumbnailNode={thumbnailNode} onOpenLink={onOpenLink} />
    </I18nProvider>,
  );
  return { html, onOpenLink };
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
  all(html, (node) => node.attrs["data-scope"] === "link-embed" && node.attrs["data-part"] === name);

describe("the embedded link preview card", () => {
  it("shows the site name, title and description of the preview as link-embed parts", () => {
    const { html } = draw({
      url: "https://www.example.com/story", title: "A story", description: "What it says",
      siteName: "Example News",
    });
    expect(part(html, "root")[0]?.attrs["data-kind"]).toBe("link");
    expect(textContent(part(html, "title")[0]!)).toBe("A story");
    expect(textContent(part(html, "description")[0]!)).toBe("What it says");
    expect(textContent(part(html, "detail")[0]!)).toBe("Example News \u00b7 example.com");
    expect(part(html, "description")[0]?.attrs["dir"]).toBe("auto");
  });

  it("always shows the address's own host, so a lying site name never replaces it", () => {
    const { html } = draw({ url: "https://evil.example/login", title: "Sign in", siteName: "Google" });
    const detail = textContent(part(html, "detail")[0]!);
    expect(detail).toContain("evil.example");
    expect(detail).toBe("Google \u00b7 evil.example");
    expect(textContent(part(html, "provider-glyph")[0]!)).toBe("EV");
    const hostile = draw({ url: "https://evil.example/", siteName: "google.com" }).html;
    expect(textContent(part(hostile, "title")[0]!)).toBe("evil.example");
    expect(textContent(part(hostile, "detail")[0]!)).toContain("evil.example");
  });

  it("falls back to the address's host when the preview has no title or site name", () => {
    const { html } = draw({ url: "https://www.example.com/story" });
    expect(textContent(part(html, "title")[0]!)).toBe("example.com");
    expect(textContent(part(html, "detail")[0]!)).toBe("example.com");
    expect(part(html, "description")).toHaveLength(0);
  });

  it("draws sender text as text, never as markup", () => {
    const hostile = "<img src=x onerror=alert(1)>";
    const { html } = draw({ url: "https://example.com/", title: hostile, description: hostile,
      siteName: hostile });
    expect(all(html, (node) => node.tag === "img")).toHaveLength(0);
    expect(html).not.toContain("<img");
    expect(textContent(part(html, "title")[0]!)).toBe(hostile);
    expect(textContent(part(html, "description")[0]!)).toBe(hostile);
    expect(textContent(part(html, "detail")[0]!)).toBe(`${hostile} \u00b7 example.com`);
  });

  it("draws the thumbnail node beside the play button, not inside it", () => {
    const { html } = draw({ url: "https://example.com/" }, vi.fn(), <i data-test="picture" />);
    const [picture] = all(html, (node) => node.attrs["data-test"] === "picture");
    expect(picture).toBeDefined();
    expect(part(html, "thumbnail")[0]?.attrs["inert"]).toBeDefined();
    for (let node = picture?.parent ?? null; node !== null; node = node.parent) {
      expect(node.tag).not.toBe("button");
    }
  });

  it("draws no thumbnail part without a node", () => {
    expect(part(draw({ url: "https://example.com/" }).html, "thumbnail")).toHaveLength(0);
  });

  it("opens nothing on its own and offers the link by name and in the browser", () => {
    const { html, onOpenLink } = draw({ url: "https://example.com/", title: "A story" });
    expect(onOpenLink).not.toHaveBeenCalled();
    expect(byRole(html, "button", "Open A story")).not.toBeNull();
    expect(byRole(html, "button", "Open in browser")).not.toBeNull();
  });

  it("asks onOpenLink once per press, with the preview's address, on the card and on the button", () => {
    const onOpenLink = vi.fn();
    const tree = LinkPreviewCard({ preview: { url: "https://example.com/story" }, onOpenLink });
    const controls = pressables(tree);
    expect(controls).toHaveLength(2);
    expect(onOpenLink).not.toHaveBeenCalled();
    controls[0]!.props.onClick?.();
    expect(onOpenLink).toHaveBeenCalledTimes(1);
    expect(onOpenLink).toHaveBeenLastCalledWith("https://example.com/story");
    controls[1]!.props.onClick?.();
    expect(onOpenLink).toHaveBeenCalledTimes(2);
  });
});
