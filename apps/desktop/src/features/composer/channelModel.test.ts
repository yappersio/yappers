import { describe, expect, it } from "vitest";

import { applyChannel, channelCandidates, channelMatches, findChannelToken } from "./channelModel";

const GENERAL = { channelId: "general", name: "general" };
const TRADING = { channelId: "trading", name: "trading-card-game" };
const LOUNGE = { channelId: "lounge", name: "Voice Lounge" };

describe("the #channel suggestion", () => {
  it("opens on a # at a word boundary and reads the typed name", () => {
    expect(findChannelToken("look at #trad", 13)).toEqual({ start: 8, end: 13, query: "trad" });
    expect(findChannelToken("#", 1)).toEqual({ start: 0, end: 1, query: "" });
    expect(findChannelToken("look at #trad", 13)?.start).toBe(8);
    expect(findChannelToken("code #trad", 10)?.start).toBe(5);
  });

  it("does not open inside a word, after a period, with no room, or after a space", () => {
    expect(findChannelToken("C#sharp", 7)).toBeNull();
    expect(findChannelToken("mail.#trad", 10)).toBeNull();
    expect(findChannelToken("/#general", 9)).toBeNull();
    expect(findChannelToken("look at # trad", 13)).toBeNull();
    expect(findChannelToken("look at #trad\nnext", 15)).toBeNull();
  });

  it("writes the channel's current name and leaves the caret after it", () => {
    expect(applyChannel("look at #trad please", { start: 8, end: 13, query: "trad" }, TRADING))
      .toEqual({ value: "look at #trading-card-game please", caret: 27 });
    expect(applyChannel("#loun", { start: 0, end: 5, query: "loun" }, LOUNGE))
      .toEqual({ value: "#Voice Lounge ", caret: 14 });
  });

  it("matches by a word start first, then by a later word, with no accent or case difference", () => {
    expect(channelMatches([GENERAL, TRADING, LOUNGE], "trad").map((row) => row.channelId))
      .toEqual(["trading"]);
    expect(channelMatches([GENERAL, TRADING, LOUNGE], "loun").map((row) => row.channelId))
      .toEqual(["lounge"]);
    expect(channelMatches([GENERAL, TRADING, LOUNGE], "card").map((row) => row.channelId))
      .toEqual(["trading"]);
    expect(channelMatches([GENERAL, TRADING, LOUNGE], "CARD").map((row) => row.channelId))
      .toEqual(["trading"]);
  });

  it("offers only text channels the reader can see", () => {
    const channels = [
      { channelId: "text", name: "general", channelType: "text" as const },
      { channelId: "voice", name: "Lounge", channelType: "voice" as const },
    ];
    expect(channelCandidates(channels)).toEqual([{ channelId: "text", name: "general" }]);
  });
});
