import { describe, expect, it } from "vitest";

import { withPollCard } from "./pollBody";

// M10 (opus-branch-polls): the card replaces the fallback line.
describe("poll body", () => {
  it("draws the card in place of the fallback text", () => {
    const parts = withPollCard(
      {
        text: "Poll: Lunch? (update to vote)",
        body: () => "Poll: Lunch? (update to vote)",
        embeds: "link previews",
        mentionsReader: true,
      },
      "card",
    );
    expect(parts).toEqual({ text: null, body: undefined, embeds: "card", mentionsReader: false });
  });
});
