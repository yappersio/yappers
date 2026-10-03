import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart, parseMarkup, textContent } from "../../test/markup";

import type { TypingSegment } from "./scopedTyping";
import { ScopedTypingLine, ScopedTypingLineView } from "./ScopedTypingLine";

const ONE: TypingSegment[] = [
  { text: "Mert", name: true },
  { text: " is typing\u2026", name: false },
];

const TWO: TypingSegment[] = [
  { text: "Mert", name: true },
  { text: " and ", name: false },
  { text: "Deniz", name: true },
  { text: " are typing\u2026", name: false },
];

const SEVERAL: TypingSegment[] = [{ text: "Several people are typing\u2026", name: false }];

function render(segments: readonly TypingSegment[] | null): string {
  return renderToStaticMarkup(<ScopedTypingLineView segments={segments} />);
}

describe("the typing line", () => {
  it("is a polite status that reads the sentence, with the names in bold", () => {
    const html = render(ONE);
    const status = byRole(html, "status");
    expect(status).not.toBeNull();
    expect(status?.attrs["data-state"]).toBe("on");
    expect(textContent(parseMarkup(html))).toBe("Mert is typing\u2026");
    expect(html).toContain("<b>Mert</b>");
    // Shown, so its words are not hidden from assistive technology.
    expect(html).toContain('data-part="who" class="hub-has-scope hub-scope-typing-line hub-has-part hub-part-who">');
  });

  it("says two typers and many typers in one sentence", () => {
    const two = render(TWO);
    expect(textContent(parseMarkup(two))).toBe("Mert and Deniz are typing\u2026");
    expect(two).toContain("<b>Mert</b>");
    expect(two).toContain("<b>Deniz</b>");
    const several = render(SEVERAL);
    expect(textContent(parseMarkup(several))).toBe("Several people are typing\u2026");
    expect(several).not.toContain("<b>");
  });

  it("keeps its room and says nothing while nobody types", () => {
    const html = render(null);
    expect(byRole(html, "status")?.attrs["data-state"]).toBe("off");
    expect(hasPart(html, "typing-line", "root")).toBe(true);
    expect(hasPart(html, "typing-line", "who")).toBe(false);
    expect(textContent(parseMarkup(html))).toBe("");
  });

  it("draws its indicator as decoration, hidden from assistive technology", () => {
    const html = render(ONE);
    expect(html).toContain('data-part="indicator" aria-hidden="true"');
    expect(html.match(/data-part="dot"/g)).toHaveLength(3);
  });

  it("reads no typers before the first answer, in both languages", () => {
    for (const locale of ["en", "tr"] as const) {
      const html = renderToStaticMarkup(
        <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
          <ScopedTypingLine spaceId={"a".repeat(64)} channelId={"b".repeat(64)} />
        </I18nProvider>,
      );
      expect(byRole(html, "status")?.attrs["data-state"]).toBe("off");
      expect(textContent(parseMarkup(html))).toBe("");
    }
  });
});
