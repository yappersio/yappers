// Structural guards for the voice-layout audit: the rules that keep a name, a bar and a badge
// from covering a face in the call stage's smallest tiles. Read from the CSS, because the
// failure is geometry no unit of the model can see.

import { beforeAll, describe, expect, it, vi } from "vitest";

let media = "";
let skin = "";
let scoped = "";

beforeAll(async () => {
  const { readFileSync } = await vi.importActual<{
    readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
  const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");
  media = read("./call-media.css");
  skin = read("../../styles/skins/voice.css");
  scoped = read("../../styles/features/scoped-voice.css");
});

/** The first rule block that starts with `selector` (after a newline), as its declarations. */
function rule(css: string, selector: string): string {
  const start = css.indexOf(`\n${selector} {`);
  const at = start >= 0 ? start : css.indexOf(`\n  ${selector} {`);
  expect(at, selector).toBeGreaterThan(-1);
  return css.slice(at, css.indexOf("}", at));
}

describe("a crowded call's small grid tile", () => {
  it("keeps the own share name above Stop and reserves its glow for hover or keyboard focus", () => {
    expect(rule(media, ".call-tile-body > .share-source-card")).toContain("padding-block-end");
    const resting = rule(media,
      '.hub-look-horizon-dark .call-tile-watch [data-call-part="stop-screen"]:not(:hover):not(:focus-visible)');
    expect(resting).toMatch(/--hub-danger-fill-edge:\s*none/);
  });

  it("reserves the name's band under the avatar so the circle is never half hidden", () => {
    const body = rule(skin, ".call-grid > .call-tile .call-tile-avatar");
    expect(body).toMatch(/padding-block-end:\s*var\(--hub-space-8\)/);
    const avatar = rule(skin,
      ".call-grid > .call-tile .call-tile-avatar > .hub-scope-avatar.hub-part-root");
    const min = Number(/clamp\((\d+)px/.exec(avatar)?.[1]);
    // The smallest tile a 25-person call gets is about 128 x 72 px: the avatar plus the 32 px
    // band must fit its height.
    expect(min + 32).toBeLessThanOrEqual(72);
  });
});

describe("a watched screen in a narrow tile", () => {
  it("lifts the name above the control bar instead of under its keys", () => {
    expect(media).toMatch(
      /@container \(max-inline-size:\d+px\) \{\s*\.call-tile:has\(> \.call-tile-bar\) \.call-tile-label \{\s*inset-block-end:calc\(var\(--hub-control-md\)/);
  });
});

describe("a watched screen's control bar in a narrow tile", () => {
  it("fits inside the tile, keeps its keys whole and drops the slider first", () => {
    const flat = media.replace(/\r?\n/g, "\n");
    const fit = flat.slice(flat.indexOf("  .call-tile-bar {\n    box-sizing"));
    expect(fit).toMatch(/max-inline-size:calc\(100% - 2 \* var\(--hub-space-2\)\)/);
    expect(fit).toMatch(/flex-wrap:wrap/);
    expect(fit).toMatch(/\.call-tile-bar > \* \{\s*flex:none;/);
    expect(fit).toMatch(/@container \(max-inline-size:\d+px\) \{\s*\.call-tile-bar \.hub-scope-stream-volume \.hub-scope-slider\.hub-part-root \{\s*display:none;/);
  });

  it("keeps the bar above the whole-tile Watch press, the pen and the control layer", () => {
    const bar = rule(media, ".call-tile-bar");
    expect(bar).toMatch(/z-index:var\(--hub-layer-local-tooltip\)/);
  });
});

describe("a phone camera picture's place", () => {
  it("fills the one-to-one stage above the chat and covers the whole canvas", () => {
    expect(media).toContain(".call-surface[data-mobile][data-one-to-one]");
    expect(media).toMatch(/data-one-to-one[\s\S]*?data-size="big"[\s\S]*?object-fit:cover/);
    expect(media).toMatch(/data-one-to-one[\s\S]*?object-position:center/);
  });

  it("contains a portrait camera on desktop and a landscape one in full view", () => {
    expect(media).toMatch(
      /:root:not\(\[data-mobile-runtime\]\) \.call-tile\[data-kind="camera"\]\[data-orientation="portrait"\][\s\S]*?object-fit:contain/);
    expect(media).toMatch(
      /data-size="large"[\s\S]*?data-orientation="landscape"[\s\S]*?object-fit:contain/);
    expect(media).toMatch(/@media \(orientation: portrait\)[\s\S]*?data-orientation="portrait"[\s\S]*?object-fit:cover/);
  });

  it("gives the small own picture a portrait shape, clear controls and name, and lifts the bar", () => {
    expect(media).toMatch(/data-size="small"\]\[data-orientation="portrait"\][\s\S]*?aspect-ratio:9 \/ 16/);
    expect(skin).toMatch(/data-size="small"\]\[data-orientation="portrait"\][\s\S]*?aspect-ratio:\s*9 \/ 16/);
    expect(media).toMatch(/data-size="small"\]\s*>\s*\.call-tile-controls[\s\S]*?inset-block-start/);
    expect(media).toMatch(/\.hub-scope-call-stage\.hub-part-bar\[data-mobile\][\s\S]*?inset-block-end:calc\(var\(--hub-mobile-safe-bottom/);
  });
});

describe("a mute or deafen badge on a voice card", () => {
  it("never covers more than about half of a small avatar", () => {
    const badge = rule(scoped, ".hub-scope-voice-tile.hub-part-badge");
    expect(badge).toMatch(/max-inline-size:\s*max\(\d+px,\s*5\d%\)/);
    expect(badge).toMatch(/max-block-size:\s*max\(\d+px,\s*5\d%\)/);
  });
});

describe("the voice-only strip that scrolls sideways", () => {
  it("fades the edge that has more tiles, like the focus strip", () => {
    for (const edge of ["[data-overflow-end]", "[data-overflow-start]",
      "[data-overflow-start][data-overflow-end]"]) {
      const selector = `.call-grid[data-voice-strip="scroll"]${edge}`;
      const at = media.indexOf(`  ${selector} {`);
      expect(at, selector).toBeGreaterThan(-1);
      expect(media.slice(at, media.indexOf("}", at)), selector).toMatch(/mask-image:linear-gradient\(to right/);
    }
  });
});
