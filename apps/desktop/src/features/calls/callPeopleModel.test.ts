import { expect, it } from "vitest";
import type { ScopedVoiceParticipant, ScopedVoiceSpeakers } from "../../bridge/scopedVoiceBridge";
import type { CameraWatch } from "./callMediaModel";
import { callColumns, callLayout, callOneToOne, callPeople, callPersonSpeaks,
  type CallScope } from "./callPeopleModel";

function people(count: number) {
  const peers: ScopedVoiceParticipant[] = Array.from({ length: count }, (_, i) => ({
    accountId: String(i), deviceId: "device", displayName: `Person ${i}`, isLocal: i === 0,
    muted: false, deafened: false, video: i === 1, blocked: false, link: null, sinceMs: i,
  }));
  return callPeople(peers, true, person => person.displayName!, new Set(), []);
}

it("keeps every person in one grid, with a camera only on the cards that show one", () => {
  const members = people(5);
  const camera = { peer: { accountId: "1", deviceId: "device" },
    generation: "1", reason: null } as CameraWatch;
  const remote = callLayout(members, [camera], false, null);
  expect(remote.cards.map(person => person.accountId)).toEqual(["0", "1", "2", "3", "4"]);
  expect(remote.focused).toBeNull();
  expect([...remote.watching.keys()]).toEqual([members[1]!.key]);
});

it("enlarges any person, camera or not, and keeps the others as a strip", () => {
  const members = people(4);
  const camera = { peer: { accountId: "1", deviceId: "device" },
    generation: "1", reason: null } as CameraWatch;
  const focused = callLayout(members, [camera], false, members[1]!.key);
  expect(focused.focused?.accountId).toBe("1");
  expect(focused.cards.map(person => person.accountId)).toEqual(["0", "2", "3"]);
  const self = callLayout(members, [], true, members[0]!.key);
  expect(self.focused?.accountId).toBe("0");
  expect(callLayout(members, [], false, members[2]!.key).focused?.accountId).toBe("2");
  expect(callLayout(members, [], false, null).cards).toHaveLength(4);
});

it("lays the grid out as one, two, two by two, then three by three", () => {
  expect(callColumns(1)).toBe(1);
  expect(callColumns(2)).toBe(2);
  expect(callColumns(3)).toBe(2);
  expect(callColumns(4)).toBe(2);
  expect(callColumns(5)).toBe(3);
  expect(callColumns(9)).toBe(3);
  expect(callColumns(26)).toBe(3);
});

it("uses the big and small pictures for any two-person call without a watched screen", () => {
  expect(callOneToOne(2, false)).toBe(true);
  expect(callOneToOne(2, true)).toBe(false);
  expect(callOneToOne(1, false)).toBe(false);
  expect(callOneToOne(3, false)).toBe(false);
});

it("selects speaking per peer", () => {
  const members = people(3);
  const scope: CallScope = { kind: "scoped", spaceId: "space", channelId: "voice", ready: true };
  const state: ScopedVoiceSpeakers = { spaceId: "space", channelId: "voice",
    speakers: [{ accountId: "1", deviceId: "device" }] };
  expect(callPersonSpeaks(members[1]!, scope, state, [])).toBe(true);
  expect(callPersonSpeaks(members[2]!, scope, state, [])).toBe(false);
  expect(callPersonSpeaks(members[1]!, scope, { ...state, channelId: "other" }, [])).toBe(false);
  expect(callPersonSpeaks(members[1]!, { ...scope, ready: false }, state, [])).toBe(false);
  expect(callPersonSpeaks({ ...members[1]!, muted: true }, scope, state, [])).toBe(false);
});
