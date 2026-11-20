import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedPoll } from "../../bridge/scopedMessageDto";
import { I18nProvider } from "../../i18n/I18nProvider";
import type { ScopedAuthorNaming } from "../scopedSpaces/scopedTimelineAdapter";

import { PollCard } from "./PollCard";
import { pollDraftValid } from "./PollCreateDialog";

const naming: ScopedAuthorNaming = {
  localAccountId: "a".repeat(64),
  localName: "Me",
  youLabel: "You",
  contacts: [],
  memberNames: new Map([["b".repeat(64), "Ada"]]),
};

function poll(overrides: Partial<ScopedPoll> = {}): ScopedPoll {
  return {
    question: "Lunch?",
    options: [
      { text: "Pizza", count: 2, chosen: true },
      { text: "Sushi", count: 1, chosen: false },
    ],
    multiple: false,
    showVoters: true,
    endsAtMs: null,
    endedAtMs: null,
    totalVotes: 2,
    myChoices: 1,
    canVote: true,
    canEnd: false,
    ...overrides,
  };
}

function render(value: ScopedPoll): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <PollCard poll={value} naming={naming} onVote={async () => true} />
    </I18nProvider>,
  );
}

describe("poll create bounds", () => {
  it("accepts 300 question characters and refuses 301", () => {
    expect(pollDraftValid("q".repeat(300), ["a", "b"])).toBe(true);
    expect(pollDraftValid("q".repeat(301), ["a", "b"])).toBe(false);
  });

  it("accepts 80 option characters and refuses 81", () => {
    expect(pollDraftValid("Q", ["o".repeat(80), "b"])).toBe(true);
    expect(pollDraftValid("Q", ["o".repeat(81), "b"])).toBe(false);
  });

  it("accepts 2 and 10 options and refuses 11", () => {
    expect(pollDraftValid("Q", ["a", "b"])).toBe(true);
    expect(pollDraftValid("Q", Array.from({ length: 10 }, (_, index) => `o${index}`))).toBe(true);
    expect(pollDraftValid("Q", Array.from({ length: 11 }, (_, index) => `o${index}`))).toBe(false);
  });

  it("refuses empty and duplicate options", () => {
    expect(pollDraftValid("Q", ["a", " "])).toBe(false);
    expect(pollDraftValid("Q", ["same", "same"])).toBe(false);
  });
});

describe("poll card", () => {
  it("draws a live card with pressable options and the vote total", () => {
    const html = render(poll());
    expect(html).toContain("Lunch?");
    expect(html).toContain("Pizza");
    expect(html).toContain("Sushi");
    expect(html).toContain("2 votes");
    expect(html).toContain('aria-pressed="true"');
    expect(html).toContain('aria-pressed="false"');
    expect(html).toContain('data-state="open"');
  });

  it("draws an ended card with no option buttons", () => {
    const html = render(poll({ canVote: false, endedAtMs: 1_700_000_000_000 }));
    expect(html).toContain('data-state="ended"');
    expect(html).not.toContain('aria-pressed=');
    expect(html).toContain("Ended");
  });

  it("says counts only and opens no voters list when show voters is off", () => {
    const html = render(poll({ showVoters: false }));
    expect(html).toContain("Counts only");
    expect(html).not.toContain("data-part=\"voters-toggle\"");
  });

  it("offers End poll only to the author of a live poll", () => {
    expect(render(poll({ canEnd: true }))).not.toContain("End poll");
    expect(render(poll({ canEnd: false }))).not.toContain("End poll");
  });
});
