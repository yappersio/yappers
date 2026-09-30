import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { loadGameIcons } from "../../shared/ui/icons/game/registry";
import { CommandResultIcon } from "./CommandResultIcon";

describe("CommandResultIcon", () => {
  it("draws the glyph its icon names when the result has no icon of its own", () => {
    const html = renderToStaticMarkup(<CommandResultIcon icon="channel" />);
    expect(html).toContain("lucide-hash");
    expect(html).not.toContain('data-scope="game-icon"');
    expect(renderToStaticMarkup(<CommandResultIcon icon="voice" gameIcon={null} />)).toContain(
      "lucide-audio-lines",
    );
  });

  it("holds a channel icon's place while the library loads, without flashing the glyph", () => {
    const html = renderToStaticMarkup(<CommandResultIcon icon="channel" gameIcon="crown" />);
    expect(html).toContain('data-scope="game-icon"');
    expect(html).toContain('data-state="empty"');
    expect(html).toContain('width="16"');
    expect(html).not.toContain("lucide-hash");
  });

  it("draws the channel's own icon instead of the glyph once the library is there", async () => {
    await loadGameIcons();
    const html = renderToStaticMarkup(<CommandResultIcon icon="channel" gameIcon="crown" />);
    expect(html).toContain('data-icon="crown"');
    expect(html).toContain('data-state="ready"');
    expect(html).not.toContain("lucide-hash");
  });

  it("falls back to the glyph for an icon the library does not have", async () => {
    await loadGameIcons();
    const html = renderToStaticMarkup(<CommandResultIcon icon="voice" gameIcon="retired-icon" />);
    expect(html).toContain("lucide-audio-lines");
    expect(html).not.toContain('data-scope="game-icon"');
  });
});
