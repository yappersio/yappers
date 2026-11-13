import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";
import { emptySeedComposer, SeedComposer, seedComposerWordCount } from "./SeedComposer";

function render(words: readonly string[], visible: boolean, invalid: readonly number[] = []): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <SeedComposer
        words={words}
        visible={visible}
        invalidWordIndexes={invalid}
        describedBy="hint"
        onWordsChange={() => {}}
        onWordLeave={() => {}}
        onPhrasePaste={() => {}}
        onLengthChange={() => {}}
      />
    </I18nProvider>,
  );
}

function inputs(html: string): string[] {
  return html.match(/<input[^>]*>/g) ?? [];
}

describe("seed composer", () => {
  it("hides every word by default as a password field", () => {
    const html = render(emptySeedComposer(), false);
    const fields = inputs(html);
    expect(fields).toHaveLength(12);
    for (const field of fields) {
      expect(field).toContain('type="password"');
      expect(field).toContain('autoComplete="off"');
    }
    expect(html).toContain('aria-label="Word 1"');
    expect(html).toContain('aria-label="Word 12"');
  });

  it("shows every word as text only while the toggle reveals them", () => {
    const fields = inputs(render(["apple", "", ""], true));
    for (const field of fields) expect(field).toContain('type="text"');
  });

  it("marks only the words that cannot be BIP39 words as invalid", () => {
    const words = emptySeedComposer();
    words[2] = "ab1";
    const fields = inputs(render(words, false, [2]));
    expect(fields[2]).toContain('aria-invalid="true"');
    expect(fields.filter((field) => field.includes("aria-invalid"))).toHaveLength(1);
  });

  it("numbers every word inside its own field", () => {
    const html = render(emptySeedComposer(), false);
    const leading = html.match(/data-scope="secret-field" data-part="leading"/g) ?? [];
    expect(leading).toHaveLength(12);
    const last = /data-part="leading" class="hub-has-scope hub-scope-secret-field hub-has-part hub-part-leading"><span data-scope="seed-composer" data-part="index"[^>]*>12\.</;
    expect(html).toMatch(last);
  });

  it("grows to 24 fields past 12 words", () => {
    expect(seedComposerWordCount(13)).toBe(24);
    expect(seedComposerWordCount(12)).toBe(12);
    expect(emptySeedComposer(20)).toHaveLength(24);
  });
});
