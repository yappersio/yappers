import { describe, expect, it } from "vitest";

import { createMarkupParser, MAX_PARSED_CHARS } from "./markupParser";
import type { BlockNode, InlineNode, MarkupDocument, TextAtom } from "./markupTypes";

/** A tree as one line: text in quotes, styled runs and blocks as calls. */
function inline(node: InlineNode): string {
  switch (node.kind) {
    case "text":
      return JSON.stringify(node.text);
    case "styled":
      return `${node.style}(${node.children.map(inline).join(" ")})`;
    case "code":
      return `code(${JSON.stringify(node.text)})`;
    case "link":
      return `link(${JSON.stringify(node.text)}${node.embeddable ? "" : " no-embed"})`;
    case "atom":
      return `atom:${node.tag}(${JSON.stringify(node.text)})`;
  }
}

function block(node: BlockNode): string {
  switch (node.kind) {
    case "paragraph":
      return `p(${node.children.map(inline).join(" ")})`;
    case "quote":
      return `quote(${node.children.map(block).join(" ")})`;
    case "code":
      const language = node.language === null ? "" : `:${node.language}`;
      return `fence${language}(${JSON.stringify(node.text)})`;
  }
}

function show(document: MarkupDocument): string {
  return document.map(block).join(" ");
}

const parser = createMarkupParser();
const read = (text: string): string => show(parser.parse(text));

describe("markup parser: styles", () => {
  it("reads plain text as one paragraph and keeps its line breaks", () => {
    expect(read("hello")).toBe('p("hello")');
    expect(read("one\ntwo\n\nthree")).toBe('p("one\\ntwo\\n\\nthree")');
    expect(read("")).toBe("");
    expect(read("  \n \n")).toBe("");
  });

  it("reads bold, italic, underline, strike-through and spoilers", () => {
    expect(read("**bold**")).toBe('p(bold("bold"))');
    expect(read("*italic*")).toBe('p(italic("italic"))');
    expect(read("_italic_")).toBe('p(italic("italic"))');
    expect(read("__under__")).toBe('p(underline("under"))');
    expect(read("~~gone~~")).toBe('p(strike("gone"))');
    expect(read("||secret||")).toBe('p(spoiler("secret"))');
    expect(read("a **b** c")).toBe('p("a " bold("b") " c")');
  });

  it("nests marks", () => {
    expect(read("**bold *and italic* bold**")).toBe(
      'p(bold("bold " italic("and italic") " bold"))',
    );
    expect(read("***both***")).toBe('p(italic(bold("both")))');
    expect(read("__*under italic*__")).toBe('p(underline(italic("under italic")))');
    expect(read("||**secret** `code`||")).toBe('p(spoiler(bold("secret") " " code("code")))');
    expect(read("~~**a**~~")).toBe('p(strike(bold("a")))');
  });

  it("keeps a mark that has no partner, or nothing between its two halves, as text", () => {
    expect(read("**oops")).toBe('p("**oops")');
    expect(read("oops**")).toBe('p("oops**")');
    expect(read("a * b * c")).toBe('p("a * b * c")');
    expect(read("2 * 3")).toBe('p("2 * 3")');
    expect(read("****")).toBe('p("****")');
    expect(read("||")).toBe('p("||")');
    expect(read("|| ||")).toBe('p("|| ||")');
    expect(read("~ not ~")).toBe('p("~ not ~")');
    expect(read("a | b")).toBe('p("a | b")');
    expect(read("||open")).toBe('p("||open")');
    expect(read("*a**")).toBe('p(italic("a") "*")');
  });

  it("opens and closes underscores only at the edge of a word", () => {
    expect(read("snake_case_name")).toBe('p("snake_case_name")');
    expect(read("__init__ here")).toBe('p(underline("init") " here")');
    expect(read("use _this_ one")).toBe('p("use " italic("this") " one")');
    expect(read("(_x_)")).toBe('p("(" italic("x") ")")');
    expect(read("_a_b")).toBe('p("_a_b")');
    expect(read("a*b*c")).toBe('p("a" italic("b") "c")');
  });

  it("keeps a mark after a backslash as itself, and a backslash before anything else", () => {
    expect(read("\\*not italic\\*")).toBe('p("*not italic*")');
    expect(read("\\*\\*not bold\\*\\*")).toBe('p("**not bold**")');
    expect(read("\\\\*x*")).toBe('p("\\\\" italic("x"))');
    expect(read("C:\\Users\\new")).toBe('p("C:\\\\Users\\\\new")');
    expect(read("\\`no code\\`")).toBe('p("`no code`")');
    expect(read("\\> not a quote")).toBe('p("> not a quote")');
    expect(read("\\@Deniz")).toBe('p("@Deniz")');
    expect(read("trailing \\")).toBe('p("trailing \\\\")');
  });

  it("closes a mark with the nearest partner and leaves the marks it crossed as text", () => {
    expect(read("~~a **b~~ c**")).toBe('p(strike("a **b") " c**")');
    expect(read("||a *b|| c*")).toBe('p(spoiler("a *b") " c*")');
    expect(read("**a**b**c**")).toBe('p(bold("a") "b" bold("c"))');
    expect(read("**bold**text**")).toBe('p(bold("bold") "text**")');
    expect(read("~~~a~~~")).toBe('p("~" strike("a") "~")');
  });

  it("bounds the nesting: a deeper mark is text", () => {
    const deep = "*a ".repeat(30) + "x" + "*".repeat(30);
    expect(() => parser.parse(deep)).not.toThrow();
    const depth = (nodes: readonly InlineNode[]): number =>
      Math.max(0, ...nodes.map((node) => (node.kind === "styled" ? 1 + depth(node.children) : 0)));
    const [paragraph] = parser.parse("*a ".repeat(30) + "x" + " a*".repeat(30));
    expect(paragraph?.kind === "paragraph" ? depth(paragraph.children) : 0).toBeLessThanOrEqual(9);
  });
});

describe("markup parser: code wins over markup", () => {
  it("reads nothing inside a code span", () => {
    expect(read("`**not bold**`")).toBe('p(code("**not bold**"))');
    expect(read("a `b` c")).toBe('p("a " code("b") " c")');
    expect(read("`https://example.com`")).toBe('p(code("https://example.com"))');
    expect(read("`||x||` ||y||")).toBe('p(code("||x||") " " spoiler("y"))');
  });

  it("lets a code span sit inside a mark, and a mark inside a code span never close it", () => {
    expect(read("**bold `code` bold**")).toBe('p(bold("bold " code("code") " bold"))');
    expect(read("**a `b** c` d**")).toBe('p(bold("a " code("b** c") " d"))');
    expect(read("*a `b* c`")).toBe('p("*a " code("b* c"))');
  });

  it("matches a code span with a run of the same length, so a backtick can sit inside", () => {
    expect(read("`` a ` b ``")).toBe('p(code("a ` b"))');
    expect(read("``x``")).toBe('p(code("x"))');
    expect(read("`a")).toBe('p("`a")');
    expect(read("``a`")).toBe('p("``a`")');
    expect(read("` `")).toBe('p("` `")');
    expect(read("``")).toBe('p("``")');
  });

  it("reads a fenced block with its language, and keeps its lines as they are", () => {
    expect(read("```js\nlet a = **1**;\n  b();\n```")).toBe('fence:js("let a = **1**;\\n  b();")');
    expect(read("```\nplain\n```")).toBe('fence("plain")');
    expect(read("```rust\nfn main() {}\n```")).toBe('fence:rust("fn main() {}")');
  });

  it("reads a fence on one line, with text before and after it as paragraphs", () => {
    expect(read("```one liner```")).toBe('fence("one liner")');
    expect(read("intro\n```x\ny\n```\noutro")).toBe('p("intro") fence:x("y") p("outro")');
    expect(read("```\ncode\n``` and more")).toBe('fence("code") p(" and more")');
    expect(read("text\n\n```a\nb\n```\n\nafter")).toBe('p("text") fence:a("b") p("after")');
  });

  it("takes text after the opening fence that is not one word as the first line of code", () => {
    expect(read("```echo hi\nmore\n```")).toBe('fence("echo hi\\nmore")');
  });

  it("keeps an unclosed or empty fence as the text it was", () => {
    expect(read("```js\nnever closed")).toBe('p("```js\\nnever closed")');
    expect(read("```\n```")).toBe('p("```\\n```")');
    expect(read("``````")).toBe('p("``````")');
  });

  it("reads no address as one inside a code block", () => {
    expect(read("```\nhttps://example.com\n```")).toBe('fence("https://example.com")');
  });
});

describe("markup parser: quotes", () => {
  it("reads consecutive lines that start with > as one quote", () => {
    expect(read("> one\n> two")).toBe('quote(p("one\\ntwo"))');
    expect(read("before\n> quoted\nafter")).toBe('p("before") quote(p("quoted")) p("after")');
    expect(read("> a\n\n> b")).toBe('quote(p("a")) quote(p("b"))');
  });

  it("reads >>> as a quote of the rest of the message, with blocks in it", () => {
    expect(read("intro\n>>> line one\nline two\n```\ncode\n```")).toBe(
      'p("intro") quote(p("line one\\nline two") fence("code"))',
    );
  });

  it("reads a fence and marks inside a quote", () => {
    expect(read("> **bold**\n> ```\n> code\n> ```")).toBe('quote(p(bold("bold")) fence("code"))');
  });

  it("does not read > without a space, or a lone > with nothing after it, as a quote", () => {
    expect(read(">no space")).toBe('p(">no space")');
    expect(read("> ")).toBe('p("> ")');
    expect(read(">")).toBe('p(">")');
    expect(read("a > b")).toBe('p("a > b")');
  });

  it("stops nesting quotes after two", () => {
    expect(read("> > > deep")).toBe('quote(quote(p("> deep")))');
  });
});

describe("markup parser: addresses and atoms", () => {
  it("reads an address inside marks, with the marks around it and not in it", () => {
    expect(read("see https://example.com/a_b_c now")).toBe(
      'p("see " link("https://example.com/a_b_c") " now")',
    );
    expect(read("**https://example.com**")).toBe('p(bold(link("https://example.com")))');
    expect(read("_www.example.com_")).toBe('p(italic(link("www.example.com")))');
    expect(read("||https://example.com||")).toBe('p(spoiler(link("https://example.com")))');
  });

  it("reads an address in angle brackets as one that asks for no preview", () => {
    expect(read("<https://example.com/x>")).toBe('p(link("https://example.com/x" no-embed))');
  });

  it("keeps the text of an atom whole, whatever marks its letters hold", () => {
    const atoms = (text: string): TextAtom[] => {
      const start = text.indexOf("yapinvite1:");
      return start < 0 ? [] : [{ start, end: text.length, tag: "invite" }];
    };
    const withAtoms = createMarkupParser({ findAtoms: atoms });
    const ticket = "yapinvite1:AB_CD-_x__y**z";
    expect(show(withAtoms.parse(`join ${ticket}`))).toBe(
      `p("join " atom:invite(${JSON.stringify(ticket)}))`,
    );
    // Code wins: an atom that starts inside a code span is not one.
    expect(show(withAtoms.parse("`yapinvite1:AAA`"))).toBe('p(code("yapinvite1:AAA"))');
    // An atom inside a mark stays inside it.
    expect(show(withAtoms.parse("**yapinvite1:AAA**"))).toBe(
      'p("**" atom:invite("yapinvite1:AAA**"))',
    );
  });
});

describe("markup parser: limits", () => {
  it("shows a text over the limit as it is, without reading it", () => {
    const long = "**a** ".repeat(MAX_PARSED_CHARS / 4);
    expect(long.length).toBeGreaterThan(MAX_PARSED_CHARS);
    const [only, ...rest] = parser.parse(long);
    expect(rest).toEqual([]);
    expect(only).toEqual({ kind: "paragraph", children: [{ kind: "text", text: long }] });
  });

  it("reads very long input in linear time, whatever it is made of", () => {
    const size = 60_000;
    const inputs = [
      "*".repeat(size),
      "_a".repeat(size / 2),
      "*a ".repeat(size / 3),
      "`a".repeat(size / 2),
      "``a`".repeat(size / 4),
      "```\n".repeat(size / 4),
      "> ".repeat(size / 2),
      "||a".repeat(size / 3),
      "https://a.b/".repeat(size / 12),
      "http://".repeat(size / 7),
      "\\".repeat(size),
      "~~a ~~b ".repeat(size / 8),
    ];
    const started = Date.now();
    for (const input of inputs) parser.parse(input);
    expect(Date.now() - started).toBeLessThan(3_000);
  });
});

describe("markup parser: the cache", () => {
  it("answers the same tree for the same text", () => {
    const own = createMarkupParser();
    expect(own.parse("a **b**")).toBe(own.parse("a **b**"));
    expect(own.parse("a **b**")).not.toBe(own.parse("a **c**"));
  });

  it("forgets the least recently used text first", () => {
    const own = createMarkupParser();
    const first = own.parse("first");
    for (let index = 0; index < 511; index += 1) own.parse(`filler ${index}`);
    expect(own.parse("first")).toBe(first);
    own.parse("one more");
    own.parse("and another");
    expect(own.parse("first")).toBe(first);
    expect(own.parse("filler 0")).not.toBe(own.parse("filler 1"));
  });

  it("does not keep a long text", () => {
    const own = createMarkupParser();
    const long = "word ".repeat(2_000);
    expect(own.parse(long)).not.toBe(own.parse(long));
  });
});

describe("markup parser: nothing a member wrote goes missing", () => {
  const MARKS = /[*_~|`>\\<\s]/gu;
  const strip = (value: string): string => value.replace(MARKS, "");

  function generator(seed: number): () => number {
    let state = seed;
    return () => {
      state = (Math.imul(state, 1_664_525) + 1_013_904_223) >>> 0;
      return state / 2 ** 32;
    };
  }

  /** Every character the tree holds, spoilers included. */
  function everything(nodes: readonly (BlockNode | InlineNode)[]): string {
    return nodes
      .map((node) => {
        switch (node.kind) {
          case "text":
          case "code":
          case "link":
          case "atom":
            return node.text;
          case "styled":
          case "paragraph":
          case "quote":
            return everything(node.children);
        }
      })
      .join("");
  }

  it("keeps every character that is not a mark, in order, for arbitrary text", () => {
    const random = generator(20_260_930);
    const pieces = [
      ...["a", "b", "c", " ", "\n", "*", "_", "~", "|", "`", ">", "\\", "<", "@", "h"],
      ...["http://x.y", "www.a.b", "```", "> ", "||", "**", ":", "/", ".", "\u{e9}", "\u{1f600}"],
    ];
    for (let round = 0; round < 400; round += 1) {
      let text = "";
      const length = 1 + Math.floor(random() * 40);
      for (let index = 0; index < length; index += 1) {
        text += pieces[Math.floor(random() * pieces.length)]!;
      }
      const document = parser.parse(text);
      expect(strip(everything(document)), JSON.stringify(text)).toBe(strip(text));
    }
  });
});
