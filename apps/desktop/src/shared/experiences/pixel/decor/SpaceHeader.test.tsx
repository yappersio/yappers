import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { I18nProvider } from "../../../../i18n/I18nProvider";
import { parseMarkup, type MarkupNode } from "../../../../test/markup";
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
  it("draws the artwork and the photo path separate from the image controller", () => {
    const root = parseMarkup(renderToStaticMarkup(<I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <SpaceHeader space={{ id: "catalog-header", name: "Scene", code: "SC" }}
        place={{ kind: "catalog", id: "pixel-istanbul" }} status="ready" />
    </I18nProvider>));
    const art = find(root, "space-header", "art");
    expect(art?.attrs["data-artwork"]).toBeUndefined();
    expect(art?.attrs["data-catalog"]).toBe("pixel-istanbul");
    expect(art?.children.some((child) => child.attrs["data-photo-for"] === "catalog-header")).toBe(true);
  });
});
