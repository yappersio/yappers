import { describe, expect, it } from "vitest";

import { adjustReferences, pickedReference, referencesForSend } from "./referenceModel";

describe("composer references", () => {
  it("records the marker and name a pick wrote", () => {
    expect(pickedReference(5, "#", "general", "channel", "c1")).toEqual({
      start: 5,
      end: 13,
      kind: "channel",
      id: "c1",
    });
  });

  it("types after a reference without touching it", () => {
    const references = [pickedReference(5, "#", "general", "channel", "c1")];
    expect(adjustReferences("hello #general", "hello #general today", references)).toEqual(
      references,
    );
  });

  it("text typed before a mention shifts its span", () => {
    expect(
      adjustReferences("hello #general", "hi there hello #general", [
        pickedReference(5, "#", "general", "channel", "c1"),
      ])[0],
    ).toEqual({ start: 14, end: 22, kind: "channel", id: "c1" });
  });

  it("editing inside a picked mention drops its reference", () => {
    expect(
      adjustReferences("hello #general", "hello #genral", [
        pickedReference(5, "#", "general", "channel", "c1"),
      ]),
    ).toEqual([]);
  });

  it("drops a reference whose marker or name is deleted", () => {
    expect(
      adjustReferences("hello #general", "hello ", [
        pickedReference(5, "#", "general", "channel", "c1"),
      ]),
    ).toEqual([]);
  });

  it("shifts for send when leading spaces are trimmed", () => {
    expect(
      referencesForSend("  #general hi", "#general hi", [
        pickedReference(2, "#", "general", "channel", "c1"),
      ]),
    ).toEqual([{ start: 0, end: 8, kind: "channel", id: "c1" }]);
  });

  it("keeps the surviving span when the refused first line is deleted (G0 finding 2)", () => {
    const restored = "#news \n#staff ";
    const references = [
      pickedReference(0, "#", "news", "channel", "news-id"),
      pickedReference(7, "#", "staff", "channel", "staff-id"),
    ];
    expect(adjustReferences(restored, "#staff ", references)).toEqual([
      { start: 0, end: 6, kind: "channel", id: "staff-id" },
    ]);
    // The same with only the newline left behind, and with the second line deleted instead.
    expect(adjustReferences(restored, "\n#staff ", references)).toEqual([
      { start: 1, end: 7, kind: "channel", id: "staff-id" },
    ]);
    expect(adjustReferences(restored, "#news ", references)).toEqual([references[0]]);
  });

  it("never drops more spans than the best single edit the two texts allow", () => {
    let seed = 11;
    const random = (limit: number) => {
      seed = (seed * 1_103_515_245 + 12_345) % 2_147_483_648;
      return seed % limit;
    };
    const alphabet = ["#", "a", " ", "\n"];
    for (let round = 0; round < 400; round += 1) {
      const previous = Array.from({ length: 2 + random(14) }, () => alphabet[random(4)]).join("");
      const references = [] as ReturnType<typeof pickedReference>[];
      for (let at = 0; at < previous.length - 1; at += 2 + random(3)) {
        if (random(2) === 0) references.push({ start: at, end: at + 2, kind: "channel", id: `c${at}` });
      }
      const cut = random(previous.length);
      const length = random(previous.length - cut + 1);
      const inserted = Array.from({ length: random(3) }, () => alphabet[random(4)]).join("");
      const next = previous.slice(0, cut) + inserted + previous.slice(cut + length);
      // Every single edit the texts allow, and the most spans any of them keeps.
      let best = -1;
      for (let start = 0; start <= Math.min(previous.length, next.length); start += 1) {
        for (let end = start; end <= previous.length; end += 1) {
          const tail = previous.length - end;
          if (previous.slice(0, start) !== next.slice(0, start) || tail > next.length - start) continue;
          if (previous.slice(end) !== next.slice(next.length - tail)) continue;
          best = Math.max(best, references.filter((reference) => !(start < reference.end && end > reference.start)).length);
        }
      }
      expect(adjustReferences(previous, next, references).length).toBe(best);
    }
  });
});
