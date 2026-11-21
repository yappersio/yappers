import { describe, expect, it } from "vitest";

const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

const CONFIG = JSON.parse(
  readFileSync(new URL("../../src-tauri/tauri.conf.json", import.meta.url), "utf8"),
) as { app: { security: Record<"csp" | "devCsp", string> } };
const CARGO = readFileSync(new URL("../../src-tauri/Cargo.toml", import.meta.url), "utf8");

function directive(csp: string, name: string): string[] | null {
  const found = csp.split(";").map((part) => part.trim()).find((part) => part.startsWith(`${name} `));
  return found?.split(/\s+/u).slice(1) ?? null;
}

describe("the main window's content security policy", () => {
  for (const key of ["csp", "devCsp"] as const) {
    const csp = CONFIG.app.security[key];

    it(`${key} closes the directives that do not fall back to default-src`, () => {
      // `base-uri` and `form-action` have no fallback: without them a stray <base> or <form>
      // could point the page's relative loads, or a submission, at any site.
      expect(directive(csp, "base-uri")).toEqual(["'none'"]);
      expect(directive(csp, "form-action")).toEqual(["'none'"]);
      expect(directive(csp, "object-src")).toEqual(["'none'"]);
    });

    it(`${key} allows no asset protocol, which the app does not build in`, () => {
      expect(CARGO).not.toMatch(/protocol-asset/u);
      expect(csp).not.toMatch(/(?:^|\s)asset:/u);
      expect(csp).not.toContain("asset.localhost");
    });
  }
});
