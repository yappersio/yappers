import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { FolderArtGlyph, folderHue } from "./FolderArt";

const spaces = ["alpha", "bravo", "charlie", "delta", "echo"].map((name) => ({
  spaceId: name.repeat(2), name, code: name.slice(0, 2).toUpperCase(), avatar: null,
}));

describe("a closed folder's art", () => {
  it("shows a 2 x 2 grid of its first four Spaces, or as many as it has", () => {
    const html = renderToStaticMarkup(<FolderArtGlyph accountId="a" folderId="f" spaces={spaces} />);
    expect(html).toContain('data-grid="4"');
    expect(html.match(/data-part="cell"/g)).toHaveLength(4);
    const two = renderToStaticMarkup(<FolderArtGlyph accountId="a" folderId="f" spaces={spaces.slice(0, 2)} />);
    expect(two.match(/data-part="cell"/g)).toHaveLength(2);
  });

  it("falls back to the folder glyph with no Spaces to show", () => {
    expect(renderToStaticMarkup(<FolderArtGlyph accountId="a" folderId="f" spaces={[]} />)).not.toContain("data-grid");
    expect(renderToStaticMarkup(<FolderArtGlyph accountId="a" folderId="f" />)).not.toContain("data-grid");
  });

  it("derives a stable colour per folder", () => {
    expect(folderHue("folder-1")).toBe(folderHue("folder-1"));
    expect(folderHue("folder-1")).toBeGreaterThanOrEqual(0);
    expect(folderHue("folder-1")).toBeLessThan(360);
  });
});
