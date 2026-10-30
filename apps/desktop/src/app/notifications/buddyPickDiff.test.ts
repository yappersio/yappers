import { expect, it } from "vitest";
import { diffBuddyPicks, parseBuddyObservations } from "./buddyPickDiff";
const names = new Map([["aiko", "Aiko"]]);
const buddy = (trustsBack: boolean) => [{ accountId: "aiko", trustsBack, trusted: false }];
it("emits once for false-to-true, and no duplicate on the next inbox update", () => {
  const baseline = diffBuddyPicks({}, buddy(false), names, 1, "baseline");
  const pick = diffBuddyPicks(baseline.observed, buddy(true), names, 2, "live");
  expect(pick.events).toHaveLength(1);
  expect(pick.events[0].quiet).toBe(false);
  expect(diffBuddyPicks(pick.observed, buddy(true), names, 3, "live").events).toEqual([]);
});
it("persists trust episodes across restart and allows a genuinely new pick", () => {
  const baseline = diffBuddyPicks({}, buddy(false), names, 1, "baseline");
  const pick = diffBuddyPicks(
    parseBuddyObservations(JSON.parse(JSON.stringify(baseline.observed))),
    buddy(true),
    names,
    2,
    "live",
  );
  expect(pick.events).toHaveLength(1);
  const restarted = parseBuddyObservations(JSON.parse(JSON.stringify(pick.observed)));
  expect(diffBuddyPicks(restarted, buddy(true), names, 3, "baseline").events).toEqual([]);
  const withdrawn = diffBuddyPicks(restarted, buddy(false), names, 4, "live");
  const again = diffBuddyPicks(withdrawn.observed, buddy(true), names, 5, "live");
  expect(again.events[0].event.id).not.toBe(pick.events[0].event.id);
});
it("keeps pre-existing picks quiet in the startup baseline", () => {
  expect(diffBuddyPicks({}, buddy(true), names, 1, "baseline").events[0].quiet).toBe(true);
  const saved = diffBuddyPicks({}, buddy(false), names, 1, "baseline").observed;
  expect(diffBuddyPicks(saved, buddy(true), names, 2, "baseline").events[0].quiet).toBe(true);
});
it("notifies for the first live pick of an unseen peer after an empty baseline", () => {
  const baseline = diffBuddyPicks({}, [], names, 1, "baseline");
  const pick = diffBuddyPicks(baseline.observed, buddy(true), names, 2, "live");
  expect(pick.events).toHaveLength(1);
  expect(pick.events[0]).toMatchObject({
    quiet: false,
    event: { kind: "buddyPicked", actor: "Aiko", source: { type: "buddy", peer: "aiko" } },
  });
  expect(diffBuddyPicks(pick.observed, buddy(true), names, 3, "live").events).toEqual([]);
});
