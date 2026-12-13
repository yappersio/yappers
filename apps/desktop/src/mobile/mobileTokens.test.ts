import { describe, expect, it } from "vitest";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync, readdirSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
  readdirSync(path: URL): string[];
};

const mobileUrl = new URL("./", import.meta.url);
const tokensUrl = new URL("../styles/tokens/", import.meta.url);
const experiencesUrl = new URL("../shared/experiences/", import.meta.url);
/** The shell's mobile stylesheets, and each pack's mobile kit stylesheet (`<pack>/mobile/*.css`). */
const sheets = [
  ...readdirSync(mobileUrl).filter((name) => name.endsWith(".css")).map((name) => new URL(name, mobileUrl)),
  ...readdirSync(experiencesUrl).flatMap((pack) => {
    const kit = new URL(`${pack}/mobile/`, experiencesUrl);
    try {
      return readdirSync(kit).filter((name) => name.endsWith(".css")).map((name) => new URL(name, kit));
    } catch {
      return [];
    }
  }),
];
const kitSheets = sheets.filter((url) => url.pathname.includes("/shared/experiences/"));
const nameOf = (url: URL) => url.pathname.split("/src/")[1] ?? url.pathname;
const read = (url: URL) => readFileSync(url, "utf8");

/** A sheet may import its scoped recipe tokens. Do not admit legacy semantic.css definitions. */
function sheetGraph(url: URL, seen = new Set<string>()): URL[] {
  if (seen.has(url.href)) return [];
  seen.add(url.href);
  const imports = [...read(url).matchAll(/@import\s+url\(["']([^"']+)["']\)/g)].map(match => new URL(match[1], url));
  for (const imported of imports) {
    expect(imported.pathname, "Phone recipe imports must stay in the token contract").toMatch(/\/styles\/tokens\/recipes\//);
  }
  return [url, ...imports.flatMap(imported => sheetGraph(imported, seen))];
}

/** Every `--hub-*` name a stylesheet declares. */
function declared(css: string): Set<string> {
  return new Set([...css.matchAll(/(--hub-[a-z0-9-]+)\s*:/g)].map((match) => match[1]));
}

/** The --m-* contract: the names the shell declares, with its defaults, in MobileFeel.css. */
const M_CONTRACT = new Set([...read(new URL("MobileFeel.css", mobileUrl)).matchAll(/(--m-[a-z0-9-]+)\s*:/g)].map((m) => m[1]));

/** The look contract every look sets: one look's colours, one experience's structure, the foundation. */
const CONTRACT = new Set([
  ...declared(readFileSync(new URL("looks/relay-dark.css", tokensUrl), "utf8")),
  ...declared(readFileSync(new URL("experiences/relay.css", tokensUrl), "utf8")),
  ...declared(readFileSync(new URL("foundation.css", tokensUrl), "utf8")),
]);

/** The top-level `@layer name { ... }` blocks of a stylesheet, with their bodies. */
function layerBlocks(css: string): { layer: string; body: string }[] {
  const blocks: { layer: string; body: string }[] = [];
  for (const match of css.matchAll(/@layer\s+([\w.-]+)\s*\{/g)) {
    let depth = 1;
    let index = (match.index ?? 0) + match[0].length;
    const start = index;
    while (depth > 0 && index < css.length) {
      if (css[index] === "{") depth += 1;
      if (css[index] === "}") depth -= 1;
      index += 1;
    }
    blocks.push({ layer: match[1], body: css.slice(start, index - 1) });
  }
  return blocks;
}

describe("mobile stylesheets", () => {
  it("read only the look contract's tokens, the bridge's insets and their own names", () => {
    const strays: string[] = [];
    for (const url of sheets) {
      const name = nameOf(url);
      const graph = sheetGraph(url);
      const own = new Set(graph.flatMap(sheet => [...declared(read(sheet))]));
      for (const sheet of graph) for (const match of read(sheet).matchAll(/var\((--hub-[a-z0-9-]+)/g)) {
        const token = match[1];
        if (CONTRACT.has(token) || own.has(token) || token.startsWith("--hub-mobile-")) continue;
        strays.push(`${name}: ${token}`);
      }
    }
    expect(strays, "Legacy semantic.css tokens never reach the phone; read the look contract.").toEqual([]);
  });

  it("sit in the mobile layers, with each look's rules in hub.mobile-skins", () => {
    for (const url of sheets) {
      const name = nameOf(url);
      const css = read(url).replace(/\/\*[\s\S]*?\*\//g, "");
      const blocks = layerBlocks(css);
      expect(blocks.length, name).toBeGreaterThan(0);
      for (const { layer, body } of blocks) {
        expect(["hub.mobile", "hub.mobile-skins", "hub.a11y"], `${name} ${layer}`).toContain(layer);
        if (kitSheets.includes(url)) expect(layer, `${name}: a kit stylesheet is a look's skin`).toBe("hub.mobile-skins");
        if (layer !== "hub.mobile-skins") {
          expect(/\.hub-exp-|data-look=/.test(body), `${name}: a look's rule outside hub.mobile-skins`).toBe(false);
        }
      }
    }
  });

  it("set and read only the --m-* names of the shell's contract", () => {
    expect(M_CONTRACT.size).toBeGreaterThan(0);
    const strays: string[] = [];
    for (const url of sheets) {
      for (const match of read(url).matchAll(/(--m-[a-z0-9-]+)/g)) {
        if (!M_CONTRACT.has(match[1])) strays.push(`${nameOf(url)}: ${match[1]}`);
      }
    }
    expect(strays).toEqual([]);
  });
});

describe("People collection tabs", () => {
  it("keeps three equal touch targets and reserves space for long labels and the pending count", () => {
    const sheet = read(new URL("MobileFriends.css", mobileUrl));
    expect(sheet).toContain("repeat(3, minmax(0, 1fr))");
    expect(sheet).toContain("min-block-size: var(--hub-hit-min)");
    expect(sheet).toMatch(/\.mobile-friends-collections button > span\s*\{[^}]*text-overflow: ellipsis/);
    expect(sheet).toMatch(/\.mobile-friends-collections small\s*\{[^}]*flex: none/);
  });

  it("clears the Horizon header arc without a second rule or a square-bottom active tab", () => {
    const horizon = read(new URL("horizon/mobile/mobile.css", experiencesUrl));
    expect(horizon).toMatch(/\.mobile-friends-toolbar\s*\{[^}]*padding-block: var\(--mobile-header-after-space\)[^}]*padding-inline:[^}]*border-block-end: 0/);
    expect(horizon).toContain("--mobile-tab-indicator-width: 0px");
    expect(horizon).toContain("--mobile-tab-radius: var(--mobile-radius-control);");
    expect(horizon).toMatch(/\.mobile-friends-collections\s*\{[^}]*background:/);
    for (const url of kitSheets) {
      if (!url.pathname.includes("/horizon/")) expect(read(url)).not.toContain("--mobile-tab-indicator-width: 0px");
    }
  });
});

describe("Horizon phone layers", () => {
  const horizon = read(new URL("horizon/mobile/mobile.css", experiencesUrl));

  it("keeps the header arc below the drawer scrim and clears all content below the bar", () => {
    expect(horizon).toMatch(/\.mobile-main\s*\{[^}]*isolation:\s*isolate/);
    expect(horizon).toMatch(/\.mobile-header\s*\{[^}]*margin-block-end:\s*var\(--mobile-header-after-space\)/);
    expect(horizon).toMatch(/\.mobile-global-call-strip\s*\{[^}]*padding-block-start:\s*0/);
    expect(horizon).not.toMatch(/\.mobile-stage\s*\{[^}]*margin-block-start:\s*-/);
  });

  it("uses the complete footer arc as the only tab bar edge", () => {
    expect(horizon).toMatch(/\.mobile-tabs\.mobile-navigation\s*\{[^}]*border-block-start:\s*0/);
    expect(horizon).toMatch(/\.mobile-navigation-bed\s*\{[^}]*block-size:\s*12px/);
    expect(horizon).toMatch(/\.mobile-horizon-dock-limb\s*\{[^}]*block-size:\s*100%/);
    expect(horizon).not.toContain(".mobile-horizon-dock-ground");
  });
});
