import { expect, it } from "vitest";
import { diffBuddyPicks, parseBuddyObservations } from "./buddyPickDiff";
const names = new Map([["aiko", "Aiko"]]);
const buddy = (trustsBack: boolean) => [{ accountId: "aiko", trustsBack, trusted: false }];
it("emits once for false-to-true, and no duplicate on the next inbox update", () => {
  const baseline = diffBuddyPicks({}, buddy(false), names, 1);
  const pick = diffBuddyPicks(baseline.observed, buddy(true), names, 2);
  expect(pick.events).toHaveLength(1);
  expect(pick.events[0].quiet).toBe(false);
  expect(diffBuddyPicks(pick.observed, buddy(true), names, 3).events).toEqual([]);
});
it("persists trust episodes across restart and allows a genuinely new pick", () => {
  const baseline = diffBuddyPicks({}, buddy(false), names, 1);
  const pick = diffBuddyPicks(parseBuddyObservations(JSON.parse(JSON.stringify(baseline.observed))),
    buddy(true), names, 2);
  expect(pick.events).toHaveLength(1);
  const restarted = parseBuddyObservations(JSON.parse(JSON.stringify(pick.observed)));
  expect(diffBuddyPicks(restarted, buddy(true), names, 3).events).toEqual([]);
  const withdrawn = diffBuddyPicks(restarted, buddy(false), names, 4);
  const again = diffBuddyPicks(withdrawn.observed, buddy(true), names, 5);
  expect(again.events[0].event.id).not.toBe(pick.events[0].event.id);
});
