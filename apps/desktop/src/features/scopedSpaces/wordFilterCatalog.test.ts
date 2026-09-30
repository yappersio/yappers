import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import type { EntryProblem } from "./wordFilterModel";

// The words of the word filter (test round 1, T34b): the failure of a blocked send in plain words
// wherever a send or an edit fails, and the small phrases that carry numbers.

const CODES = ["scoped_word_filter_blocked", "scoped_rejected", "scoped_internal"] as const;

describe("a send the word filter blocks, in plain words", () => {
  it("says what to do, in both languages, without showing the code", () => {
    const en = enCatalog.scopedSpaces.errorMessage("scoped_word_filter_blocked");
    const tr = trCatalog.scopedSpaces.errorMessage("scoped_word_filter_blocked");
    expect(en).toBe("This Space's word filter blocks that message. Change the words and send it again.");
    expect(tr).toBe(
      "Bu Space'in kelime filtresi o mesaj\u0131 engelliyor. Kelimeleri de\u011fi\u015ftirip tekrar g\u00f6nder.",
    );
    for (const line of [en, tr]) expect(line).not.toContain("scoped_");
  });

  it("is its own line, not the one for an unknown code, in both languages", () => {
    for (const catalog of [enCatalog, trCatalog]) {
      const blocked = catalog.scopedSpaces.errorMessage("scoped_word_filter_blocked");
      const unknown = catalog.scopedSpaces.errorMessage("no_such_code");
      const rejected = catalog.scopedSpaces.errorMessage("scoped_rejected");
      expect(blocked).not.toBe(unknown);
      expect(blocked).not.toBe(rejected);
    }
  });

  it("differs from the line for every other code the same catalog names", () => {
    for (const catalog of [enCatalog, trCatalog]) {
      const lines = CODES.map((code) => catalog.scopedSpaces.errorMessage(code));
      expect(new Set(lines).size).toBe(CODES.length);
    }
  });
});

describe("the phrases that carry a number", () => {
  const UNITS = ["days", "hours", "minutes", "soon", "expired"] as const;

  it("names every unit of time left, in both languages, for any count", () => {
    for (const catalog of [enCatalog, trCatalog]) {
      for (const unit of UNITS) {
        for (const count of [0, 1, 2, 30]) {
          expect(catalog.wordFilter.section.timeLeft(unit, count).length).toBeGreaterThan(0);
        }
      }
    }
  });

  it("puts the count where it belongs, and agrees with it in English", () => {
    const en = enCatalog.wordFilter.section;
    expect(en.timeLeft("days", 1)).toBe("1 day left");
    expect(en.timeLeft("days", 3)).toBe("3 days left");
    expect(en.timeLeft("hours", 1)).toBe("1 hour left");
    expect(en.timeLeft("minutes", 2)).toBe("2 minutes left");
    expect(en.queueCount(1)).toBe("1 message");
    expect(en.queueCount(2)).toBe("2 messages");
    expect(en.added(1)).toBe("Added 1 word.");
    expect(en.added(3)).toBe("Added 3 words.");
    expect(en.saveConfirmDetail(1, 0)).toBe(
      "1 word will stop being filtered for everyone in this Space.",
    );
    expect(en.saveConfirmDetail(0, 2)).toBe(
      "2 built-in lists will stop being filtered for everyone in this Space.",
    );
    expect(en.saveConfirmDetail(3, 1)).toBe(
      "3 words and 1 built-in list will stop being filtered for everyone in this Space.",
    );
  });

  it("does the same in Turkish, which does not inflect after a number", () => {
    const tr = trCatalog.wordFilter.section;
    expect(tr.timeLeft("days", 3)).toBe("3 g\u00fcn kald\u0131");
    expect(tr.timeLeft("hours", 1)).toBe("1 saat kald\u0131");
    expect(tr.timeLeft("minutes", 2)).toBe("2 dakika kald\u0131");
    expect(tr.queueCount(2)).toBe("2 mesaj");
    expect(tr.added(3)).toBe("3 kelime eklendi.");
    expect(tr.limits(4, 1000, 64)).toBe("4 / 1.000 kelime. Her kelime en fazla 64 bayt.");
    expect(tr.saveConfirmDetail(3, 1)).toBe(
      "3 kelime ve 1 yerle\u015fik liste bu Space'teki herkes i\u00e7in filtrelenmeyi b\u0131rakacak.",
    );
  });

  it("gives every reason a word cannot be added its own line, in both languages", () => {
    const problems: EntryProblem[] = ["empty", "star", "too_long", "control", "no_letter", "duplicate", "limit"];
    for (const catalog of [enCatalog, trCatalog]) {
      const lines = problems.map((problem) => catalog.wordFilter.section.entryProblem(problem, "spam"));
      expect(new Set(lines).size).toBe(problems.length);
      // The one line that names the word says which.
      expect(catalog.wordFilter.section.entryProblem("duplicate", "spam")).toContain("spam");
    }
  });
});
