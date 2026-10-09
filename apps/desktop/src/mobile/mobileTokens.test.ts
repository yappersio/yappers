import { describe, expect, it } from "vitest";

/** Node's file reader, typed locally (the desktop app has no Node type definitions). */
const nodeFs: string = "node:fs";
const { readFileSync, readdirSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
  readdirSync(path: URL): string[];
};

const mobileUrl = new URL("./", import.meta.url);
const tokensUrl = new URL("../styles/tokens/", import.meta.url);
const sheets = readdirSync(mobileUrl).filter((name) => name.endsWith(".css")).sort();
const read = (name: string) => readFileSync(new URL(name, mobileUrl), "utf8");

/** Every `--hub-*` name a stylesheet declares. */
function declared(css: string): Set<string> {
  return new Set([...css.matchAll(/(--hub-[a-z0-9-]+)\s*:/g)].map((match) => match[1]));
}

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
    for (const name of sheets) {
      const css = read(name);
      const own = declared(css);
      for (const match of css.matchAll(/var\((--hub-[a-z0-9-]+)/g)) {
        const token = match[1];
        if (CONTRACT.has(token) || own.has(token) || token.startsWith("--hub-mobile-")) continue;
        strays.push(`${name}: ${token}`);
      }
    }
    expect(strays, "Legacy semantic.css tokens never reach the phone; read the look contract.").toEqual([]);
  });

  it("sit in the mobile layers, with each look's rules in hub.mobile-skins", () => {
    for (const name of sheets) {
      const css = read(name).replace(/\/\*[\s\S]*?\*\//g, "");
      const blocks = layerBlocks(css);
      expect(blocks.length, name).toBeGreaterThan(0);
      for (const { layer, body } of blocks) {
        expect(["hub.mobile", "hub.mobile-skins", "hub.a11y"], `${name} ${layer}`).toContain(layer);
        if (layer !== "hub.mobile-skins") {
          expect(/\.hub-exp-|data-look=/.test(body), `${name}: a look's rule outside hub.mobile-skins`).toBe(false);
        }
      }
    }
  });
});
