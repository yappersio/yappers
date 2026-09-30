import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { parseMarkup, textContent, type MarkupNode } from "../../test/markup";

import { DropOverlay } from "./DropOverlay";

function render(count: number, locale: "en" | "tr" = "en"): MarkupNode {
  const html = renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <DropOverlay rect={{ left: 288, top: 112, width: 872, height: 780 }} count={count} portal={false} />
    </I18nProvider>,
  );
  return parseMarkup(html).children[0];
}

function part(root: MarkupNode, name: string): MarkupNode {
  const visit = (node: MarkupNode): MarkupNode | null => {
    if (node.attrs["data-scope"] === "drop-overlay" && node.attrs["data-part"] === name) return node;
    for (const child of node.children) {
      const found = visit(child);
      if (found !== null) return found;
    }
    return null;
  };
  const found = visit(root);
  expect(found, name).not.toBeNull();
  return found as MarkupNode;
}

describe("the overlay a file dragged over the conversation lights", () => {
  it("covers the conversation's box and is left out of the reading order", () => {
    const root = render(2);
    expect(root.attrs["aria-hidden"]).toBe("true");
    const style = root.attrs.style;
    expect(style).toContain("--drop-left:288px");
    expect(style).toContain("--drop-top:112px");
    expect(style).toContain("--drop-width:872px");
    expect(style).toContain("--drop-height:780px");
  });

  it("says what letting go does, with the number of files dragged", () => {
    expect(textContent(part(render(2), "title"))).toBe("Drop 2 files to add them to your message");
    expect(textContent(part(render(1), "title"))).toBe("Drop the file to add it to your message");
  });

  it("names the most a message can carry", () => {
    expect(textContent(part(render(2), "hint"))).toBe("A message can carry up to 8 files");
  });

  it("counts a drag that reports no files as one", () => {
    expect(textContent(part(render(0), "title"))).toBe("Drop the file to add it to your message");
  });

  it("speaks Turkish", () => {
    expect(textContent(part(render(3, "tr"), "title"))).toBe(
      "3 dosyayı mesajına eklemek için bırak",
    );
    expect(textContent(part(render(3, "tr"), "hint"))).toBe("Bir mesaja en fazla 8 dosya eklenebilir");
  });
});
