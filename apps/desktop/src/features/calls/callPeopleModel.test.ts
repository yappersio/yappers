import { expect, it } from "vitest";
import type { ScopedVoiceParticipant, ScopedVoiceSpeakers } from "../../bridge/scopedVoiceBridge";
import type { CameraWatch } from "./callMediaModel";
import { callLayout, callListed, callPeople, callPersonSpeaks,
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
  const remote = callLayout(members, [camera], false, null, false);
  expect(remote.cards.map(person => person.accountId)).toEqual(["0", "1", "2", "3", "4"]);
  expect(remote.rows).toHaveLength(0);
  expect(remote.focused).toBeNull();
  expect([...remote.watching.keys()]).toEqual([members[1]!.key]);
  const listed = callLayout(members, [camera], true, null, true);
  expect(listed.cards.map(person => person.accountId)).toEqual(["0", "1"]);
  expect(listed.rows.map(person => person.accountId)).toEqual(["2", "3", "4"]);
});

it("enlarges a camera card only while its camera shows, and keeps the others as a strip", () => {
  const members = people(4);
  const camera = { peer: { accountId: "1", deviceId: "device" },
    generation: "1", reason: null } as CameraWatch;
  const focused = callLayout(members, [camera], false, members[1]!.key, false);
  expect(focused.focused?.accountId).toBe("1");
  expect(focused.cards.map(person => person.accountId)).toEqual(["0", "2", "3"]);
  const self = callLayout(members, [], true, members[0]!.key, false);
  expect(self.focused?.accountId).toBe("0");
  expect(callLayout(members, [], false, members[0]!.key, false).focused).toBeNull();
  expect(callLayout(members, [], false, members[2]!.key, false).cards).toHaveLength(4);
  expect(callListed(25, false)).toBe(false);
  expect(callListed(26, false)).toBe(true);
  expect(callListed(2, true)).toBe(true);
});

it("uses one large-call list apart from decoder selection and selects speaking per peer", () => {
  const members = people(30), layout = callLayout(members, [], false, null, callListed(30, false));
  expect(layout.cards).toHaveLength(0);
  expect(layout.rows).toHaveLength(30);
  const scope: CallScope = { kind: "scoped", spaceId: "space", channelId: "voice", ready: true };
  const state: ScopedVoiceSpeakers = { spaceId: "space", channelId: "voice",
    speakers: [{ accountId: "1", deviceId: "device" }] };
  expect(callPersonSpeaks(members[1]!, scope, state, [])).toBe(true);
  expect(callPersonSpeaks(members[2]!, scope, state, [])).toBe(false);
  expect(callPersonSpeaks(members[1]!, scope, { ...state, channelId: "other" }, [])).toBe(false);
  expect(callPersonSpeaks(members[1]!, { ...scope, ready: false }, state, [])).toBe(false);
  expect(callPersonSpeaks({ ...members[1]!, muted: true }, scope, state, [])).toBe(false);
});
