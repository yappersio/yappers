import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart, optionValues, parseMarkup, textContent, type MarkupNode } from "../../test/markup";

import { MentionSuggestionList, type MentionSuggestionListProps } from "./MentionSuggestionList";
import type { MentionCandidate } from "./mentionModel";
import { EMOJI } from "./emojiData";

const KENJI: MentionCandidate = { accountId: "k".repeat(64), name: "Kenji Sato", online: true };
const SOFIA: MentionCandidate = { accountId: "s".repeat(64), name: "Sofia Rossi", online: false };
const ELIF: MentionCandidate = { accountId: "e".repeat(64), name: "Elif Yıldız", online: null };

function render(overrides: Partial<MentionSuggestionListProps> = {}, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <MentionSuggestionList
        anchor={null}
        open
        items={[KENJI, SOFIA, ELIF]}
        query=""
        activeIndex={0}
        listId="mention-list"
        onHover={() => undefined}
        onPick={() => undefined}
        onDismiss={() => undefined}
        portal={false}
        {...overrides}
      />
    </I18nProvider>,
  );
}

function options(html: string): MarkupNode[] {
  const found: MarkupNode[] = [];
  const visit = (node: MarkupNode) => {
    if (node.attrs.role === "option") found.push(node);
    for (const child of node.children) visit(child);
  };
  visit(parseMarkup(html));
  return found;
}

/** The element of `node` that is the combobox part `name`. */
function part(node: MarkupNode, name: string): MarkupNode {
  const visit = (candidate: MarkupNode): MarkupNode | null => {
    if (candidate.attrs["data-scope"] === "combobox" && candidate.attrs["data-part"] === name) return candidate;
    for (const child of candidate.children) {
      const found = visit(child);
      if (found !== null) return found;
    }
    return null;
  };
  const found = visit(node);
  expect(found, name).not.toBeNull();
  return found as MarkupNode;
}

function hasStatus(row: MarkupNode): boolean {
  const visit = (node: MarkupNode): boolean =>
    node.attrs["data-part"] === "item-status" || node.children.some(visit);
  return visit(row);
}

describe("the @mention suggestion list", () => {
  it("is a named listbox with one option per person, in the order given", () => {
    const html = render();
    expect(byRole(html, "listbox", "People you can mention")).not.toBeNull();
    expect(byRole(html, "listbox", "People you can mention")?.attrs.id).toBe("mention-list");
    expect(optionValues(html, "People you can mention")).toEqual([KENJI.accountId, SOFIA.accountId, ELIF.accountId]);
    expect(options(html).map((option) => textContent(part(option, "item-text")))).toEqual([
      "Kenji Sato",
      "Sofia Rossi",
      "Elif Yıldız",
    ]);
  });

  it("names each row for the input to point at, and marks the highlighted one", () => {
    const rows = options(render({ activeIndex: 1 }));
    expect(rows.map((row) => row.attrs.id)).toEqual([
      "mention-list-option-0",
      "mention-list-option-1",
      "mention-list-option-2",
    ]);
    expect(rows.map((row) => row.attrs["aria-selected"])).toEqual(["false", "true", "false"]);
    expect(rows.map((row) => row.attrs["data-highlighted"])).toEqual([undefined, "", undefined]);
  });

  it("says Online for those who are, and nothing for those who are not or are not known", () => {
    const rows = options(render());
    expect(rows.map((row) => row.attrs["data-online"])).toEqual(["", undefined, undefined]);
    expect(rows.map((row) => hasStatus(row))).toEqual([true, false, false]);
  });

  it("marks the letters typed in the name they match", () => {
    const html = render({ query: "ke" });
    const [kenji, sofia] = options(html);
    const name = part(kenji, "item-text");
    expect(textContent(part(name, "item-match"))).toBe("Ke");
    expect(name.children.map((child) => child.tag)).toEqual(["mark", "#text"]);
    // A name the letters do not match is shown as it is.
    expect(part(sofia, "item-text").children.map((child) => child.tag)).toEqual(["#text"]);
  });

  it("gives each person a picture and the whole name to read", () => {
    const html = render();
    expect(hasPart(html, "combobox", "item-avatar")).toBe(true);
    expect(options(html)).toHaveLength(3);
  });

  it("is nothing when nobody is left to offer", () => {
    expect(render({ items: [] })).toBe("");
  });

  it("is nothing while closed", () => {
    expect(render({ open: false })).toBe("");
  });

  it("speaks Turkish", () => {
    const html = render({}, "tr");
    expect(byRole(html, "listbox", "Bahsedebileceğin kişiler")).not.toBeNull();
    expect(textContent(part(options(html)[0], "item-status"))).toBe("Çevrimiçi");
  });
});

describe("emoji suggestions in the existing mention list", () => {
  const joy = EMOJI.find((entry) => entry.shortcode === "joy")!;
  const laughing = EMOJI.find((entry) => entry.shortcode === "laughing")!;

  it("uses the shared listbox with glyphs, shortcodes and localized names instead of people", () => {
    const html = render({ items: [joy, laughing], query: "jo" });
    expect(byRole(html, "listbox", "Emoji suggestions")).not.toBeNull();
    expect(optionValues(html, "Emoji suggestions")).toEqual([joy.char, laughing.char]);
    const rows = options(html);
    expect(textContent(part(rows[0], "item-emoji"))).toBe(joy.char);
    expect(textContent(part(rows[0], "item-emoji-name"))).toBe("face with tears of joy");
    expect(textContent(part(rows[0], "item-match"))).toBe("jo");
    expect(rows.map(hasStatus)).toEqual([false, false]);
  });

  it("keeps the existing active-descendant option identifiers and highlight contract", () => {
    const rows = options(render({ items: [joy, laughing], activeIndex: 1 }));
    expect(rows[1].attrs.id).toBe("mention-list-option-1");
    expect(rows[1].attrs["aria-selected"]).toBe("true");
    expect(rows[1].attrs["data-highlighted"]).toBe("");
  });

  it("speaks Turkish while keeping standard shortcodes unchanged", () => {
    const html = render({ items: [joy] }, "tr");
    expect(byRole(html, "listbox", "Emoji \u00f6nerileri")).not.toBeNull();
    expect(textContent(part(options(html)[0], "item-text"))).toContain(":joy:");
    expect(textContent(part(options(html)[0], "item-emoji-name"))).toBe(joy.tr);
  });
});
