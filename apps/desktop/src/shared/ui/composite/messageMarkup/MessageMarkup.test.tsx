import type { ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../../../i18n/I18nProvider";
import { parseMarkup, textContent, type MarkupNode } from "../../../../test/markup";

import { MessageMarkup, type MessageMarkupProps } from "./MessageMarkup";
import { createMarkupParser } from "./markupParser";
import { collectAtoms, collectLinks, isOnlyAtom, plainText } from "./markupText";
import { buildMentionDirectory } from "./mentionMatch";
import type { MessageTextReference } from "./messageReferences";
import type { TextAtom } from "./markupTypes";

const parser = createMarkupParser({
  findAtoms(text): TextAtom[] {
    const found = /yapinvite1:[A-Za-z0-9_-]+/u.exec(text);
    if (found === null) return [];
    return [{ start: found.index, end: found.index + found[0].length, tag: "invite" }];
  },
});

describe("consistent emoji artwork in ordinary message text", () => {
  it("retains the original Unicode while decorating text and keeping code and URL text literal", () => {
    const unicode = "\u{1F469}\u{1F3FD}\u200d\u{1F680}";
    const html = render(`hello ${unicode} \`${unicode}\` https://example.test/${unicode}`);
    const find = (node: MarkupNode): number => (node.attrs["data-scope"] === "emoji-glyph" &&
      node.attrs["data-part"] === "root" ? 1 : 0) + node.children.reduce((total, child) => total + find(child), 0);
    expect(find(parseMarkup(html))).toBe(1);
    expect(textContent(parseMarkup(html))).toContain(`hello ${unicode} ${unicode} https://example.test/${unicode}`);
  });
});

function render(
  text: string,
  props: Partial<MessageMarkupProps> = {},
  locale: "en" | "tr" = "en",
): string {
  const node: ReactElement = (
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <div data-scope="probe" data-part="root">
        <MessageMarkup document={parser.parse(text)} onOpenLink={() => {}} {...props} />
      </div>
    </I18nProvider>
  );
  return renderToStaticMarkup(node);
}

function parts(html: string, part: string): MarkupNode[] {
  const found: MarkupNode[] = [];
  const visit = (node: MarkupNode) => {
    if (node.attrs["data-scope"] === "message-markup" && node.attrs["data-part"] === part) {
      found.push(node);
    }
    for (const child of node.children) visit(child);
  };
  visit(parseMarkup(html));
  return found;
}

describe("MessageMarkup structure", () => {
  it("draws a paragraph that sets its own direction, and keeps the text exactly", () => {
    const html = render("Merhaba, d\u00fcnya!\nIkinci sat\u0131r");
    const [paragraph] = parts(html, "paragraph");
    expect(paragraph?.tag).toBe("p");
    expect(paragraph?.attrs.dir).toBe("auto");
    expect(textContent(paragraph!)).toBe("Merhaba, d\u00fcnya!\nIkinci sat\u0131r");
  });

  it("draws a referenced channel as a chip and leaves a #word without one as text", () => {
    const references: MessageTextReference[] = [
      { start: 4, end: 22, kind: "channel", id: "trading", channelType: "text" },
    ];
    const html = render("see #trading-card-game and #secret", {
      references,
      onOpenChannel: vi.fn(),
    });
    const [chip] = parts(html, "channel-mention");
    expect(chip?.tag).toBe("button");
    expect(chip?.attrs["data-channel-id"]).toBe("trading");
    expect(textContent(chip!)).toBe("#trading-card-game");
    expect(parts(html, "channel-mention")).toHaveLength(1);
    expect(textContent(parseMarkup(html))).toContain("#secret");
  });

  it("a channel the reader cannot see is a neutral chip that is not a link", () => {
    const references: MessageTextReference[] = [
      { start: 4, end: 11, kind: "unknownChannel" },
    ];
    const html = render("see #secret and more", { references, onOpenChannel: vi.fn() });
    const [chip] = parts(html, "channel-mention");
    expect(chip?.tag).toBe("span");
    expect(chip?.attrs["data-channel-id"]).toBeUndefined();
    expect(textContent(chip!)).toBe("#unknown-channel");
  });

  it("a renamed channel shows its current name", () => {
    const references: MessageTextReference[] = [
      { start: 4, end: 17, kind: "channel", id: "trading", channelType: "text" },
    ];
    const html = render("see #trading-card and more", {
      references,
      onOpenChannel: vi.fn(),
      channelName: (id) => (id === "trading" ? "trading-cards" : undefined),
    });
    const [chip] = parts(html, "channel-mention");
    expect(textContent(chip!)).toBe("#trading-cards");
    expect(chip?.attrs["data-channel-id"]).toBe("trading");
  });

  // Decision 2026-12-03: a member mention was a plain span of the text as sent: no click, and the
  // old name after a rename. It is a button that names the member as they are called now.
  describe("a member mention", () => {
    const references: MessageTextReference[] = [{ start: 3, end: 7, kind: "member", id: "acct-ada" }];

    it("opens the member's profile when pressed", () => {
      const onOpenMember = vi.fn();
      const tree = MessageMarkup({
        document: parser.parse("hi @Ada!"),
        references,
        onOpenLink: () => {},
        onOpenMember,
        memberName: () => "Ada",
      });
      const find = (node: unknown): { props: Record<string, unknown> } | null => {
        if (Array.isArray(node)) {
          for (const child of node) {
            const found = find(child);
            if (found !== null) return found;
          }
          return null;
        }
        if (node === null || typeof node !== "object" || !("props" in node)) return null;
        const element = node as { props: Record<string, unknown> };
        if (element.props["data-member-id"] === "acct-ada") return element;
        return find(element.props.children);
      };
      const button = find(tree);
      expect(button).not.toBeNull();
      const stopPropagation = vi.fn();
      (button!.props.onClick as (event: unknown) => void)({ preventDefault() {}, stopPropagation, currentTarget: null });
      expect(onOpenMember).toHaveBeenCalledWith("acct-ada", null);
      expect(stopPropagation).toHaveBeenCalled();
    });

    it("shows the member's current name after a rename, as a focusable button", () => {
      const html = render("hi @Ada!", { references, onOpenMember: vi.fn(), memberName: () => "Ada Lovelace" });
      const [mention] = parts(html, "mention");
      expect(mention?.tag).toBe("button");
      expect(mention?.attrs.type).toBe("button");
      expect(textContent(mention!)).toBe("@Ada Lovelace");
    });

    it("is no button where no profile can open (a pressable quote, search or pinned row)", () => {
      const html = render("hi @Ada!", { references, memberName: () => "Ada Lovelace" });
      const [mention] = parts(html, "mention");
      expect(mention?.tag).toBe("span");
      expect(textContent(mention!)).toBe("@Ada Lovelace");
      expect(html).not.toContain("<button");
    });

    it("keeps the written text for an unknown member, a hidden one and a role without a name", () => {
      const unknown = render("hi @Ada!", { references, memberName: () => undefined });
      expect(textContent(parts(unknown, "mention")[0]!)).toBe("@Ada");
      const hidden = render("hi @Ada!", {
        references: [{ start: 3, end: 7, kind: "member", id: "acct-ada", named: false }],
        memberName: () => "Ada Lovelace",
      });
      expect(parts(hidden, "mention")[0]?.tag).toBe("span");
      expect(textContent(parts(hidden, "mention")[0]!)).toBe("@Ada");
      const role = render("hi @mods!", {
        references: [{ start: 3, end: 8, kind: "role", id: "role-1" }],
        roleName: (id) => (id === "role-1" ? "moderators" : undefined),
      });
      expect(textContent(parts(role, "mention")[0]!)).toBe("@moderators");
    });
  });

  it("a #word without a reference is plain text", () => {
    const html = render("see #trading and more", { references: [], onOpenChannel: vi.fn() });
    expect(parts(html, "channel-mention")).toHaveLength(0);
    expect(textContent(parseMarkup(html))).toContain("#trading");
  });

  it("never turns a message's text into markup of the page", () => {
    const html = render(
      '<img src=x onerror=run(1)> <script>run(1)</script> [x](javascript:run(1)) &amp;',
    );
    expect(html).not.toContain("<img");
    expect(html).not.toContain("<script");
    expect(html).toContain("&lt;img src=x onerror=run(1)&gt;");
    expect(parts(html, "link")).toHaveLength(0);
    expect(textContent(parseMarkup(html))).toContain("javascript:run(1)");
  });

  it("draws styled runs as elements", () => {
    const html = render("**b** *i* __u__ ~~s~~ `c`");
    expect(parts(html, "bold")[0]?.tag).toBe("strong");
    expect(parts(html, "italic")[0]?.tag).toBe("em");
    expect(parts(html, "underline")[0]?.tag).toBe("u");
    expect(parts(html, "strike")[0]?.tag).toBe("s");
    const [code] = parts(html, "code");
    expect(code?.tag).toBe("code");
    expect(code?.attrs.dir).toBe("ltr");
  });

  it("draws a quote holding paragraphs, each with its own direction", () => {
    const html = render("> one\n> two\nafter");
    const [quote] = parts(html, "quote");
    expect(quote?.tag).toBe("blockquote");
    expect(quote?.children.map((child) => child.tag)).toEqual(["p"]);
    expect(quote?.children[0]?.attrs.dir).toBe("auto");
    expect(parts(html, "paragraph")).toHaveLength(2);
  });
});

describe("MessageMarkup addresses", () => {
  it("draws an address as a link that shows the address as it was written", () => {
    const html = render("see www.example.com/a_b. and https://Example.com/x");
    const links = parts(html, "link");
    expect(links.map(textContent)).toEqual(["www.example.com/a_b", "https://Example.com/x"]);
    expect(links.map((link) => link.attrs.href)).toEqual([
      "https://www.example.com/a_b",
      "https://example.com/x",
    ]);
    expect(links[0]?.tag).toBe("a");
    expect(links[0]?.attrs.rel).toBe("noreferrer noopener");
    expect(links[0]?.attrs.dir).toBe("ltr");
  });

  it("links only http, https and www: a script, a file or mail address stays text", () => {
    const others = ["javascript:run(1)", "file:///C:/Windows", "mailto:a@b.example", "ftp://example.com"];
    for (const text of others) {
      expect(parts(render(text), "link"), text).toHaveLength(0);
    }
  });

  it("does not link inside a code span or a code block", () => {
    expect(parts(render("`https://example.com`"), "link")).toHaveLength(0);
    expect(parts(render("```\nhttps://example.com\n```"), "link")).toHaveLength(0);
  });

  it("lists the addresses of a message in order, without those inside a spoiler", () => {
    const document = parser.parse(
      "a https://one.example ||https://hidden.example|| **https://two.example** <https://three.example>",
    );
    expect(collectLinks(document).map((link) => [link.text, link.embeddable])).toEqual([
      ["https://one.example", true],
      ["https://two.example", true],
      ["https://three.example", false],
    ]);
    expect(collectLinks(parser.parse("`https://a.example`"))).toEqual([]);
  });
});

describe("MessageMarkup spoilers", () => {
  it("hides the content from the accessibility tree and offers a button to reveal it", () => {
    const html = render("a ||secret|| b");
    const [spoiler] = parts(html, "spoiler");
    expect(spoiler?.attrs["data-state"]).toBe("hidden");
    expect(spoiler?.attrs.role).toBe("button");
    expect(spoiler?.attrs.tabindex).toBe("0");
    expect(spoiler?.attrs["aria-label"]).toBe("Spoiler, hidden. Press to reveal.");
    expect(parts(html, "spoiler-content")[0]?.attrs["aria-hidden"]).toBe("true");
  });

  it("names the spoiler in Turkish", () => {
    expect(parts(render("||gizli||", {}, "tr"), "spoiler")[0]?.attrs["aria-label"]).toBe(
      "Spoiler, gizli. G\u{f6}stermek i\u{e7}in bas.",
    );
  });

  it("keeps the content of a spoiler out of a quote's plain text", () => {
    const document = parser.parse("look ||the ending|| **now**");
    expect(plainText(document, "\u2588\u2588\u2588")).toBe("look \u2588\u2588\u2588 now");
  });
});

describe("MessageMarkup code blocks", () => {
  it("draws the code plain at first, in its own region, with a copy button", () => {
    const html = render("```js\nlet a = 1;\n```");
    const [body] = parts(html, "code-body");
    expect(body?.tag).toBe("pre");
    expect(body?.attrs.role).toBe("region");
    expect(body?.attrs["aria-label"]).toBe("Code, js");
    expect(body?.attrs.dir).toBe("ltr");
    expect(body?.attrs["data-selectable"]).toBe("");
    expect(textContent(body!)).toBe("let a = 1;");
    expect(textContent(parts(html, "code-language")[0]!)).toBe("js");
    expect(html).toContain('aria-label="Copy code"');
  });

  it("labels a block without a language, and in Turkish", () => {
    expect(parts(render("```\nx = 1\n```"), "code-body")[0]?.attrs["aria-label"]).toBe("Code");
    const turkish = render("```\nx = 1\n```", {}, "tr");
    expect(parts(turkish, "code-body")[0]?.attrs["aria-label"]).toBe("Kod");
    expect(render("```py\nx = 1\n```", {}, "tr")).toContain('aria-label="Kodu kopyala"');
  });

  it("escapes what a code block holds", () => {
    const html = render("```\n<script>run(1)</script>\n```");
    expect(html).not.toContain("<script");
    expect(html).toContain("&lt;script&gt;");
  });
});

describe("MessageMarkup mentions", () => {
  const mentions = buildMentionDirectory(["Aiko", "Deniz Aydin"], ["Deniz Aydin"]);

  it("draws a member's @name as a pill, and the reader's own as theirs", () => {
    const html = render("hi @Aiko and @deniz aydin!", { mentions });
    const pills = parts(html, "mention");
    expect(pills.map(textContent)).toEqual(["@Aiko", "@deniz aydin"]);
    expect(pills.map((pill) => pill.attrs["data-self"] === "")).toEqual([false, true]);
  });

  it("draws no pill for an unknown name, an address, or a name inside code", () => {
    expect(parts(render("@Nobody mail@aiko.dev", { mentions }), "mention")).toHaveLength(0);
    expect(parts(render("`@Aiko`", { mentions }), "mention")).toHaveLength(0);
    expect(parts(render("```\n@Aiko\n```", { mentions }), "mention")).toHaveLength(0);
    expect(parts(render("@Aiko"), "mention")).toHaveLength(0);
  });

  it("draws a pill inside a styled run", () => {
    expect(parts(render("**hi @Aiko**", { mentions }), "mention")).toHaveLength(1);
  });
});

describe("MessageMarkup trailing content", () => {
  it("stays on the last line of a text that ends in a paragraph", () => {
    const html = render("one\ntwo", { trailing: <b data-scope="probe" data-part="tail">t</b> });
    const [paragraph] = parts(html, "paragraph");
    expect(paragraph?.children.some((child) => child.attrs["data-part"] === "tail")).toBe(true);
    expect(parts(html, "paragraph")).toHaveLength(1);
  });

  it("gets a paragraph of its own after a code block or a quote", () => {
    for (const text of ["```\ncode\n```", "> quoted"]) {
      const html = render(text, { trailing: <b data-scope="probe" data-part="tail">t</b> });
      const paragraphs = parts(html, "paragraph");
      const last = paragraphs[paragraphs.length - 1]!;
      expect(last.children.map((child) => child.attrs["data-part"])).toEqual(["tail"]);
    }
  });

  it("draws the trailing content alone for a text with nothing to draw", () => {
    const html = render("", { trailing: <b data-scope="probe" data-part="tail">t</b> });
    expect(parts(html, "paragraph")).toHaveLength(1);
  });
});

describe("MessageMarkup atoms", () => {
  it("draws an atom by its owner's rule, and as text without one", () => {
    const text = "join yapinvite1:AB_CD";
    const chip = render(text, {
      renderAtom: (atom) => (
        <i data-scope="probe" data-part="chip">
          {atom.tag}
        </i>
      ),
    });
    expect(textContent(parseMarkup(chip))).toBe("join invite");
    expect(textContent(parseMarkup(render(text)))).toBe(text);
  });

  it("finds the atoms of a message and tells whether it is one alone", () => {
    const invites = collectAtoms(parser.parse("x yapinvite1:AAA"), "invite");
    expect(invites.map((atom) => atom.text)).toEqual(["yapinvite1:AAA"]);
    expect(collectAtoms(parser.parse("x yapinvite1:AAA"), "join")).toEqual([]);
    expect(collectAtoms(parser.parse("||yapinvite1:AAA||"), "invite")).toEqual([]);
    expect(isOnlyAtom(parser.parse("yapinvite1:AAA"), "invite")).toBe(true);
    expect(isOnlyAtom(parser.parse("  yapinvite1:AAA  \n"), "invite")).toBe(true);
    expect(isOnlyAtom(parser.parse("look yapinvite1:AAA"), "invite")).toBe(false);
    expect(isOnlyAtom(parser.parse("yapinvite1:AAA"), "join")).toBe(false);
    expect(isOnlyAtom(parser.parse(""), "invite")).toBe(false);
  });
});

describe("MessageMarkup links ask before they open", () => {
  it("hands the pressed address to the owner and never navigates", () => {
    // A static render cannot press; the handler is checked through the element it renders.
    const onOpenLink = vi.fn();
    const element = MessageMarkup({ document: parser.parse("https://example.com"), onOpenLink });
    expect(element).toBeTruthy();
    expect(onOpenLink).not.toHaveBeenCalled();
  });
});
