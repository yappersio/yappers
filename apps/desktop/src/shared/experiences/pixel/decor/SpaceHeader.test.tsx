import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { I18nProvider } from "../../../../i18n/I18nProvider";
import { parseMarkup, textContent, type MarkupNode } from "../../../../test/markup";
import { SpaceHeader } from "./SpaceHeader";

const photo = vi.hoisted(() => vi.fn());
vi.mock("../../../../features/scopedSpaces/SpaceHeaderPhoto", () => ({
  SpaceHeaderPhoto: ({ spaceId }: { spaceId: string }) => { photo(spaceId); return <span data-photo-for={spaceId} />; },
}));
function find(root: MarkupNode, scope: string, part: string): MarkupNode | undefined {
  if (root.attrs["data-scope"] === scope && root.attrs["data-part"] === part) return root;
  for (const child of root.children) { const result = find(child, scope, part); if (result !== undefined) return result; }
}

describe("Pixel sized header adapter", () => {
  it("keeps the artwork photo, mask hooks, title and accessible encryption without a full source background", () => {
    for (const locale of ["en", "tr"] as const) {
      const markup = renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <SpaceHeader space={{ id: "p5-header", name: "My place", code: "P5" }}
          place={{ kind: "artwork", id: "tokyo" }} status="ready" />
      </I18nProvider>);
      const root = parseMarkup(markup), art = find(root, "space-header", "art");
      expect(art?.attrs["aria-hidden"]).toBe("true");
      expect(art?.attrs["data-artwork"]).toBe("tokyo");
      expect(art?.attrs.style).toContain("background-size:100% 100%");
      expect(art?.attrs.style).not.toContain("background-image");
      expect(art?.children.some((child) => child.attrs["data-photo-for"] === "p5-header")).toBe(true);
      expect(textContent(find(root, "space-header", "name") ?? root)).toBe("My place");
      expect(textContent(find(root, "space-header", "e2ee") ?? root)).toContain("E2E");
      expect(markup).not.toContain("tokyo-last-frame");
      expect(photo).toHaveBeenCalledWith("p5-header");
    }
  });
  it("keeps the generated pixel scene and photo path separate from the image controller", () => {
    const root = parseMarkup(renderToStaticMarkup(<I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <SpaceHeader space={{ id: "generated-header", name: "Scene", code: "SC" }}
        place={{ kind: "generated", seed: "pixel-p5", variant: 0 }} status="ready" />
    </I18nProvider>));
    const art = find(root, "space-header", "art");
    expect(art?.attrs["data-artwork"]).toBeUndefined();
    expect(find(root, "space-header", "scene")).toBeDefined();
    expect(art?.children.some((child) => child.attrs["data-photo-for"] === "generated-header")).toBe(true);
  });
});
