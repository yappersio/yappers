import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";

import { ScopedChannelSearchPanel } from "./ScopedChannelSearchPanel";
import { scopedMatchExcerpt } from "./ScopedSearchResultRow";

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);

// Zustand v5's `useStore` reports `getInitialState()` as its server snapshot,
// so `renderToStaticMarkup` sees no seeded search entry: this covers the
// panel's first ("prompt") state; the query, paging and generations are
// covered in `scopedSearchQuery.test.ts`, the jump in `scopedSearchJump.test.ts`.
describe("ScopedChannelSearchPanel", () => {
  function render(locale: "en" | "tr" = "en") {
    return renderToStaticMarkup(
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <ScopedChannelSearchPanel
          spaceId={SPACE_ID}
          channelId={CHANNEL_ID}
          channelName="general"
          naming={{
            localAccountId: "c".repeat(64),
            localName: null,
            youLabel: "You",
            contacts: [],
            memberNames: new Map(),
          }}
          onClose={() => {}}
          onJump={async () => "loaded"}
          onReturnToField={() => {}}
        />
      </I18nProvider>,
    );
  }

  it("opens titled for its channel on the prompt, not a fabricated loading or result state", () => {
    const html = render();
    expect(byRole(html, "heading", "Results in #general")).not.toBeNull();
    expect(byRole(html, "button", "Close search")).not.toBeNull();
    expect(html).toContain("Search this channel&#x27;s messages.");
    expect(html).not.toContain("No messages matched");
    expect(html).not.toContain("More results");
  });

  it("speaks Turkish", () => {
    expect(byRole(render("tr"), "heading", "#general sonu\u00e7lar\u0131")).not.toBeNull();
  });
});

describe("scopedMatchExcerpt", () => {
  it("marks the first match, folding case and accents but keeping the original spelling", () => {
    expect(scopedMatchExcerpt("Meet at \u0130stanbul Airport", "istanbul")).toEqual({
      cut: false,
      before: "Meet at ",
      match: "\u0130stanbul",
      after: " Airport",
    });
    expect(scopedMatchExcerpt("Caf\u00e9 on Friday", "cafe").match).toBe("Caf\u00e9");
  });

  it("cuts a long lead with an ellipsis and keeps the match in view", () => {
    const text = `${"lorem ipsum ".repeat(10)}needle and more`;
    const excerpt = scopedMatchExcerpt(text, "needle");
    expect(excerpt.cut).toBe(true);
    expect(excerpt.match).toBe("needle");
    expect(Array.from(excerpt.before).length).toBeLessThanOrEqual(36);
    // The lead starts at a word, never mid-word.
    expect(excerpt.before.startsWith("lorem") || excerpt.before.startsWith("ipsum")).toBe(true);
  });

  it("keeps emoji whole around the match", () => {
    const excerpt = scopedMatchExcerpt("\u{1F389} party \u{1F389}", "party");
    expect(excerpt.before).toBe("\u{1F389} ");
    expect(excerpt.after).toBe(" \u{1F389}");
  });

  it("folds as the backend does: ligatures, full-width letters, decomposed accents, doubled spaces", () => {
    expect(scopedMatchExcerpt("A \ufb01ne day", "fine").match).toBe("\ufb01ne");
    expect(scopedMatchExcerpt("\uff28\uff35\uff22 meetup", "hub").match).toBe("\uff28\uff35\uff22");
    expect(scopedMatchExcerpt("Cafe\u0301 on Friday", "cafe").match).toBe("Cafe\u0301");
    expect(scopedMatchExcerpt("rooftop bar tonight", "rooftop   bar").match).toBe("rooftop bar");
  });

  it("never splits an emoji sequence at the cut", () => {
    const family = "\u{1F468}\u200d\u{1F469}\u200d\u{1F467}";
    const excerpt = scopedMatchExcerpt(`${family.repeat(40)}needle`, "needle");
    expect(excerpt.cut).toBe(true);
    expect(excerpt.before.startsWith("\u{1F468}")).toBe(true);
    expect(excerpt.before.length % family.length).toBe(0);
  });

  it("falls back to the text's start when the fold finds no match", () => {
    expect(scopedMatchExcerpt("  two   spaces ", "zzz")).toEqual({
      cut: false,
      before: "two spaces",
      match: "",
      after: "",
    });
  });
});
