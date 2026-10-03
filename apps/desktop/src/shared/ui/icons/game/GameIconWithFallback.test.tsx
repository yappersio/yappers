import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { parseMarkup } from "../../../../test/markup";
import { GameIconWithFallback, useGameIconStatus } from "./GameIconWithFallback";
import { loadGameIcons } from "./registry";

const FALLBACK = <span data-testid="fallback">#</span>;

function StatusProbe({ id }: { id: string | null }) {
  return <output>{useGameIconStatus(id)}</output>;
}

function status(id: string | null): string {
  return renderToStaticMarkup(<StatusProbe id={id} />).replace(/<[^>]+>/gu, "");
}

describe("GameIconWithFallback before the registry has loaded", () => {
  it("keeps the icon's place as an empty box, so the fallback never flashes", () => {
    const html = renderToStaticMarkup(
      <GameIconWithFallback id="crown" size={18} fallback={FALLBACK} />,
    );
    const svg = parseMarkup(html).children[0];
    expect(svg.tag).toBe("svg");
    expect(svg.attrs["data-state"]).toBe("empty");
    expect(svg.attrs.width).toBe("18");
    expect(html).not.toContain("fallback");
    expect(status("crown")).toBe("loading");
  });

  it("draws the fallback at once when there is no id", () => {
    const html = renderToStaticMarkup(<GameIconWithFallback id={null} fallback={FALLBACK} />);
    expect(html).toContain('data-testid="fallback"');
    expect(html).not.toContain("<svg");
    expect(status(null)).toBe("unknown");
  });
});

describe("GameIconWithFallback", () => {
  it("draws the icon the library holds", async () => {
    await loadGameIcons();
    const html = renderToStaticMarkup(<GameIconWithFallback id="crown" fallback={FALLBACK} />);
    const svg = parseMarkup(html).children[0];
    expect(svg.attrs["data-icon"]).toBe("crown");
    expect(svg.attrs["data-state"]).toBe("ready");
    expect(html).not.toContain("fallback");
    expect(status("crown")).toBe("known");
  });

  it("draws the fallback for an id the library no longer has, prototype names included", async () => {
    await loadGameIcons();
    for (const id of ["retired-icon", "__proto__", "constructor", "toString"]) {
      const html = renderToStaticMarkup(<GameIconWithFallback id={id} fallback={FALLBACK} />);
      expect(html, id).toContain('data-testid="fallback"');
      expect(html, id).not.toContain("<svg");
      expect(status(id), id).toBe("unknown");
    }
  });

  it("passes the size, the accessible name and the class on to the icon", async () => {
    await loadGameIcons();
    const html = renderToStaticMarkup(
      <GameIconWithFallback id="crown" size={14} title="Owner" className="mark" fallback={FALLBACK} />,
    );
    const svg = parseMarkup(html).children[0];
    expect(svg.attrs.width).toBe("14");
    expect(svg.attrs["aria-label"]).toBe("Owner");
    expect(svg.attrs.class.split(/\s+/)).toEqual([
      "mark", "hub-has-scope", "hub-scope-game-icon", "hub-has-part", "hub-part-root",
    ]);
    expect(svg.attrs["data-scope"]).toBe("game-icon");
    expect(svg.attrs["data-part"]).toBe("root");
  });
});
