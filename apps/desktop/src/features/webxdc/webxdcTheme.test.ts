import { describe, expect, it, vi } from "vitest";

import hostSource from "../../../src-tauri/src/webxdc/theme.rs?raw";
import { readYappTheme, YAPP_THEME_TOKENS } from "./webxdcTheme";

const { readFileSync, readdirSync } = await vi.importActual<{
  readFileSync(path: URL, encoding: "utf8"): string;
  readdirSync(path: URL): string[];
}>("node:fs");
function cssIn(directory: string): Record<string, string> {
  const base = new URL(`../../styles/tokens/${directory}`, import.meta.url);
  return Object.fromEntries(readdirSync(base).filter((file: string) => file.endsWith(".css"))
    .map((file: string) => [`${directory}${file}`, readFileSync(new URL(file, base), "utf8")]));
}
const looks = cssIn("looks/");
const experiences = cssIn("experiences/");
const tokenFiles = cssIn("");

/** Which file kind defines a Yapp token: colours per look, shape and type per experience, the rest anywhere. */
function ownerOf(name: string): Record<string, string> {
  if (/^(radius-|font-|control-)/u.test(name)) return experiences;
  if (/^(text-size|space-)/u.test(name)) return tokenFiles;
  return looks;
}

describe("the look a themed Yapp gets", () => {
  it("mirrors the app tokens and drops anything that is not a plain value", () => {
    const values: Record<string, string> = {
      "--hub-action-primary-bg": " #8fd1ff ",
      "--hub-surface-canvas": "url(x) ; } body {",
      "--hub-font-ui": "\"Segoe UI Variable\", system-ui",
      "--hub-text-primary": "",
    };
    const theme = readYappTheme((token) => values[token] ?? "", "Horizon", "dark");
    expect(theme.look).toBe("horizon");
    expect(theme.vars).toEqual({ accent: "#8fd1ff", "font-body": "\"Segoe UI Variable\", system-ui" });
  });

  it("names exactly the property set the host accepts", () => {
    const block = hostSource.slice(hostSource.indexOf("THEME_VARS"), hostSource.indexOf("];", hostSource.indexOf("THEME_VARS")));
    const host = [...block.matchAll(/"([a-z0-9-]+)"/gu)].map((match) => match[1]);
    expect(Object.keys(YAPP_THEME_TOKENS).sort()).toEqual(host.sort());
  });

  it("only ever names the fixed property set", () => {
    const theme = readYappTheme(() => "1px", "lens", "light");
    expect(Object.keys(theme.vars).sort()).toEqual(Object.keys(YAPP_THEME_TOKENS).sort());
  });

  it("takes every value from a token that each look (colours) or experience (radius, font, control height) really defines", () => {
    expect(Object.keys(looks).length).toBeGreaterThanOrEqual(10);
    expect(Object.keys(experiences).length).toBeGreaterThanOrEqual(7);
    for (const [name, token] of Object.entries(YAPP_THEME_TOKENS)) {
      const files = ownerOf(name);
      for (const [file, css] of Object.entries(files)) {
        // text-size and spacing are device-wide tokens: at least one token file defines them.
        if (files === tokenFiles) continue;
        expect(css.includes(`${token}:`), `${token} (--yp-${name}) is missing from ${file}`).toBe(true);
      }
      if (files === tokenFiles) {
        expect(Object.values(files).some((css) => css.includes(`${token}:`)), `${token} is defined nowhere`).toBe(true);
      }
    }
  });

  it("keeps every colour a look gives a Yapp (nothing the plain-value filter drops)", () => {
    // Resolved colours, font stacks and shadows as the browser reports them are plain text.
    const resolved = {
      "--hub-surface-reading-solid": "rgb(13, 24, 48)",
      "--hub-font-ui": "\"Segoe UI Variable Text\", \"Inter\", system-ui, sans-serif",
      "--hub-shadow-raised": "rgba(0, 0, 0, 0.55) 0px 8px 18px -10px, rgba(0, 0, 0, 0.2) 0px 1px 2px 0px",
      "--hub-accent-soft": "color(srgb 0.56 0.82 1 / 0.16)",
      "--hub-line-subtle": "oklch(0.8 0.05 250 / 0.12)",
    };
    const theme = readYappTheme((token) => resolved[token as keyof typeof resolved] ?? "", "horizon", "dark");
    expect(theme.vars.bg).toBe("rgb(13, 24, 48)");
    expect(theme.vars["font-body"]).toContain("\"Inter\"");
    expect(theme.vars.shadow).toContain("rgba(0, 0, 0, 0.55)");
    expect(theme.vars["accent-soft"]).toBe("color(srgb 0.56 0.82 1 / 0.16)");
    expect(theme.vars.border).toBe("oklch(0.8 0.05 250 / 0.12)");
  });
});
