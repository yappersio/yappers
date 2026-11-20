import { describe, expect, it } from "vitest";

const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

import { GIPHY_MEDIA_HOSTS } from "./giphyUrl";

const CONFIG = JSON.parse(
  readFileSync(new URL("../../../src-tauri/tauri.conf.json", import.meta.url), "utf8"),
) as { app: { security: Record<"csp" | "devCsp", string> } };

function directive(csp: string, name: string): string[] {
  const found = csp.split(";").map((part) => part.trim()).find((part) => part.startsWith(`${name} `));
  return found?.split(/\s+/u) ?? [];
}

const MEDIA_ORIGINS = GIPHY_MEDIA_HOSTS.map((host) => `https://${host}`);

describe("the GIPHY content security policy", () => {
  for (const key of ["csp", "devCsp"] as const) {
    it(`${key} allows exactly the enumerated media hosts and the API host`, () => {
      const csp = CONFIG.app.security[key];
      expect(directive(csp, "img-src")).toEqual([
        "img-src",
        "'self'",
        "blob:",
        "asset:",
        "http://asset.localhost",
        ...MEDIA_ORIGINS,
      ]);
      expect(directive(csp, "connect-src")).toContain("https://api.giphy.com");
      expect(csp).not.toContain("*.giphy.com");
      expect(csp).not.toContain("https://giphy.com ");
      expect(directive(csp, "media-src")).toEqual(["media-src", "'self'", "blob:"]);
    });
  }

  it("adds the same GIPHY origins to the dev policy", () => {
    for (const name of ["img-src", "connect-src"] as const) {
      const production = directive(CONFIG.app.security.csp, name).filter((token) =>
        token.includes("giphy"));
      const development = directive(CONFIG.app.security.devCsp, name).filter((token) =>
        token.includes("giphy"));
      expect(development).toEqual(production);
    }
  });
});

describe("the Rust and TypeScript media host lists", () => {
  it("are exactly the same seven hosts", () => {
    const source = readFileSync(
      new URL("../../../../../crates/hub-core/src/giphy.rs", import.meta.url),
      "utf8",
    );
    const block = /pub const GIPHY_MEDIA_HOSTS: \[&str; 7\] = \[([\s\S]*?)\];/u.exec(source);
    expect(block).not.toBeNull();
    const hosts = [...(block?.[1] ?? "").matchAll(/"([^"]+)"/gu)].map((match) => match[1]);
    expect(hosts).toEqual([...GIPHY_MEDIA_HOSTS]);
  });
});
