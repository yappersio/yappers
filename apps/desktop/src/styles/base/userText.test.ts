import { describe, expect, it } from "vitest";

const nodeFs: string = "node:fs";
const { readFileSync } = (await import(/* @vite-ignore */ nodeFs)) as {
  readFileSync(path: URL, encoding: "utf8"): string;
};

const CSS = readFileSync(new URL("./user-text.css", import.meta.url), "utf8");

/** The declarations of the `[data-user-text]` rule. */
function userTextRule(): string {
  const match = /(?:^|\n)\[data-user-text\]\s*\{([^}]*)\}/u.exec(CSS);
  return match?.[1] ?? "";
}

describe("user-written text", () => {
  it("is a bidi isolate, so a direction mark in a name never reorders the app's text after it", () => {
    // A display name ending in a right-to-left override would otherwise draw the rest of the
    // line backwards (a message time "12:30" as "03:21").
    expect(userTextRule()).toMatch(/(?:^|;|\s)unicode-bidi:\s*isolate\s*;/u);
  });
});
