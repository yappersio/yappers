import { describe, expect, it } from "vitest";

import { linkFacts, matchLinkAt } from "./linkSyntax";

/** The address text `matchLinkAt` finds at the first "h", "w" or "<" of `text` that starts one. */
function found(text: string): { text: string; href: string; embeddable: boolean } | null {
  for (let index = 0; index < text.length; index += 1) {
    const match = matchLinkAt(text, index);
    if (match !== null) {
      return {
        text: text.slice(match.start, match.end),
        href: match.href,
        embeddable: match.embeddable,
      };
    }
  }
  return null;
}

const shown = (text: string): string | null => found(text)?.text ?? null;

describe("matchLinkAt", () => {
  it("finds http, https and www addresses in any case, opening them as https or as written", () => {
    expect(found("https://example.com")).toEqual({
      text: "https://example.com",
      href: "https://example.com/",
      embeddable: true,
    });
    expect(found("go to HTTP://EXAMPLE.COM/A now")?.href).toBe("http://example.com/A");
    expect(found("www.example.com/path?x=1#top")).toEqual({
      text: "www.example.com/path?x=1#top",
      href: "https://www.example.com/path?x=1#top",
      embeddable: true,
    });
  });

  it("leaves out the punctuation that ends a sentence", () => {
    for (const mark of [".", ",", "!", "?", ";", ":", "'", '"']) {
      expect(shown(`see https://example.com/a${mark}`), mark).toBe("https://example.com/a");
    }
    expect(shown("see https://example.com/a...")).toBe("https://example.com/a");
    expect(shown("https://example.com/a?")).toBe("https://example.com/a");
    expect(shown("https://example.com/a?b=c")).toBe("https://example.com/a?b=c");
  });

  it("keeps the brackets an address opens and leaves out those it does not", () => {
    expect(shown("(see https://example.com/a)")).toBe("https://example.com/a");
    expect(shown("[https://example.com/a]")).toBe("https://example.com/a");
    expect(shown("{https://example.com/a}")).toBe("https://example.com/a");
    expect(shown("https://en.wikipedia.org/wiki/Rust_(programming_language)")).toBe(
      "https://en.wikipedia.org/wiki/Rust_(programming_language)",
    );
    expect(shown("(https://en.wikipedia.org/wiki/Rust_(programming_language))")).toBe(
      "https://en.wikipedia.org/wiki/Rust_(programming_language)",
    );
    expect(shown("https://example.com/a)).")).toBe("https://example.com/a");
  });

  it("stops at the marks that close markup, and inside quotes and angle brackets", () => {
    expect(shown("**https://example.com/a**")).toBe("https://example.com/a");
    expect(shown("_https://example.com/a_")).toBe("https://example.com/a");
    expect(shown("~~https://example.com/a~~")).toBe("https://example.com/a");
    expect(shown("||https://example.com/a||")).toBe("https://example.com/a");
    expect(shown("https://example.com/a||text")).toBe("https://example.com/a");
    expect(shown("https://example.com/a_b_c")).toBe("https://example.com/a_b_c");
    expect(shown('"https://example.com/a"')).toBe("https://example.com/a");
    expect(shown("https://example.com/a<b>")).toBe("https://example.com/a");
  });

  it("stops at CJK and general punctuation after the address", () => {
    expect(shown("https://example.com/a\u3002then")).toBe("https://example.com/a");
    expect(shown("https://example.com/a\u2026")).toBe("https://example.com/a");
    expect(shown("https://example.com/a\uff09")).toBe("https://example.com/a");
  });

  it("asks for no preview for an address in angle brackets, and shows it without them", () => {
    expect(found("<https://example.com/x>")).toEqual({
      text: "https://example.com/x",
      href: "https://example.com/x",
      embeddable: false,
    });
    expect(found("<www.example.com>")?.embeddable).toBe(false);
    // Without its closing bracket, or with a space inside, it is an ordinary address.
    const ordinary = { text: "https://example.com/x", embeddable: true };
    expect(found("<https://example.com/x")).toMatchObject(ordinary);
    expect(found("<https://example.com/x y>")).toMatchObject(ordinary);
    expect(found("<b>bold</b>")).toBeNull();
  });

  it("never shows an address with a direction or invisible character in it, in angle brackets too", () => {
    // A right-to-left override would draw the rest of the address backwards, so the address the
    // reader sees is not the one that opens; a zero-width space hides where it really ends.
    for (const mark of ["‮", "‭", "⁦", "⁧", "⁨", "​", "‏", "⁠", "؜", "﻿"]) {
      const text = `<https://example.com/${mark}moc.elpmaxe-eurt//:sptth>`;
      const link = found(text);
      expect(link?.text).toBe("https://example.com/");
      expect(link?.text.includes(mark)).toBe(false);
      expect(found(`https://example.com/${mark}x`)?.text).toBe("https://example.com/");
    }
  });

  it("links only addresses that stand alone, not part of a word, a path or an email", () => {
    expect(found("xhttps://example.com")).toBeNull();
    expect(found("a/https://example.com")).toBeNull();
    expect(found("name@www.example.com")).toBeNull();
    expect(found("foo.https://example.com")).toBeNull();
    expect(found("x=https://example.com")).toBeNull();
    expect(shown("(https://example.com)")).toBe("https://example.com");
    expect(shown("text:https://example.com")).toBe("https://example.com");
  });

  it("links only web addresses with a host", () => {
    for (const text of [
      "ftp://example.com",
      "javascript:run(1)",
      "mailto:a@b.example",
      "file:///C:/Windows",
      "data:text/html,hi",
      "https://",
      "http://.",
      "https:///x",
      "www.what",
      "www.",
      "example.com",
    ]) {
      expect(found(text), text).toBeNull();
    }
    expect(found("http://localhost:3000/x")?.href).toBe("http://localhost:3000/x");
    expect(found("http://[::1]:8080/x")?.href).toBe("http://[::1]:8080/x");
    expect(found("http://192.168.0.1/admin")?.href).toBe("http://192.168.0.1/admin");
  });

  it("opens a non-ASCII host as its ASCII form, keeping what was written for display", () => {
    const written = "https://\u043f\u0440\u0438\u043c\u0435\u0440.\u0440\u0444/\u043f\u0443\u0442\u044c";
    const address = found(written);
    expect(address?.text).toBe(written);
    expect(address?.href.startsWith("https://xn--e1afmkfd.xn--p1ai/")).toBe(true);
  });

  it("does not link an address longer than the limit", () => {
    expect(found(`https://example.com/${"a".repeat(5_000)}`)).toBeNull();
    expect(found(`https://example.com/${"a".repeat(4_000)}`)).not.toBeNull();
  });

  it("reads a long run of address starts in linear time", () => {
    const started = Date.now();
    found("http://".repeat(20_000));
    found("https://a.b/".repeat(10_000) + ")".repeat(10_000));
    expect(Date.now() - started).toBeLessThan(2_000);
  });
});

describe("linkFacts", () => {
  it("never shows a label's site or text as the address that opens", () => {
    const facts = linkFacts("Sign in: https://accounts.gооgle.com/", "https://evil.example/x")!;
    expect(facts.host).toBe("evil.example");
    expect(facts.hostShown).toBe("evil.example");
    expect(`${facts.before}${facts.hostShown}${facts.after}`).toBe("https://evil.example/x");
  });

  it("splits an address round its host", () => {
    const facts = linkFacts(
      "https://Docs.Example.com:8080/guide?page=2",
      "https://docs.example.com:8080/guide?page=2",
    );
    expect(facts).toEqual({
      href: "https://docs.example.com:8080/guide?page=2",
      host: "docs.example.com",
      hostShown: "docs.example.com",
      nonAscii: false,
      credentials: false,
      before: "https://",
      after: ":8080/guide?page=2",
    });
  });

  it("gives a non-ASCII host in both forms", () => {
    const text = "https://\u041f\u0440\u0438\u043c\u0435\u0440.\u0440\u0444/x";
    const facts = linkFacts(text, new URL(text).href);
    expect(facts?.host).toBe("xn--e1afmkfd.xn--p1ai");
    expect(facts?.hostShown).toBe("\u043f\u0440\u0438\u043c\u0435\u0440.\u0440\u0444");
    expect(facts?.nonAscii).toBe(true);
    expect(facts?.after).toBe("/x");
  });

  it("names the real host of an address that hides behind a user name", () => {
    const address = "https://accounts.google.com@evil.example/login";
    const facts = linkFacts(address, address);
    expect(facts?.host).toBe("evil.example");
    expect(facts?.credentials).toBe(true);
    expect(facts?.before).toBe("https://accounts.google.com@");
    expect(facts?.after).toBe("/login");
  });

  it("splits a bare www address and an IPv6 one", () => {
    const bare = linkFacts("www.example.com/a", "https://www.example.com/a");
    expect(bare).toMatchObject({ host: "www.example.com", before: "https://", after: "/a" });
    const six = linkFacts("http://[::1]:8080/x", "http://[::1]:8080/x");
    expect(six).toMatchObject({ host: "[::1]", before: "http://", after: ":8080/x" });
  });

  it("has no facts for an address that is not a web address", () => {
    expect(linkFacts("javascript:run(1)", "javascript:run(1)")).toBeNull();
    expect(linkFacts("nonsense", "nonsense")).toBeNull();
    expect(linkFacts("ftp://example.com", "ftp://example.com/")).toBeNull();
  });
});
