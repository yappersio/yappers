import { describe, expect, it } from "vitest";

import hostSource from "../../../src-tauri/src/webxdc/theme.rs?raw";
import { readYappTheme, YAPP_THEME_TOKENS } from "./webxdcTheme";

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
});
