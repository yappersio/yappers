import { expect, it } from "vitest";
import type { ScopedVoiceParticipant, ScopedVoiceSpeakers } from "../../bridge/scopedVoiceBridge";
import type { CameraWatch } from "./callMediaRuntime";
import { callPeople, callRoster, callPersonSpeaks, type CallScope } from "./callPeopleModel";

function people(count: number) {
  const peers: ScopedVoiceParticipant[] = Array.from({ length: count }, (_, i) => ({
    accountId: String(i), deviceId: "device", displayName: `Person ${i}`, isLocal: i === 0,
    muted: false, deafened: false, video: i === 1, blocked: false, link: null, sinceMs: i,
  }));
  return callPeople(peers, true, person => person.displayName!, new Set(), []);
}

it("retains every camera-off and off-page participant when a remote or local picture is on", () => {
  const members = people(5);
  const camera = { peer: { accountId: "1", deviceId: "device" },
    generation: "1", reason: null } as CameraWatch;
  const remote = callRoster(members, [camera], false);
  expect(remote.pictures.map(person => person.accountId)).toEqual(["1"]);
  expect(remote.roster.map(person => person.accountId)).toEqual(["0", "2", "3", "4"]);
  const self = callRoster(members, [camera], true);
  expect(self.pictures.map(person => person.accountId)).toEqual(["0", "1"]);
  expect(self.roster.map(person => person.accountId)).toEqual(["2", "3", "4"]);
  expect(new Set([...self.pictures, ...self.roster].map(person => person.key)).size).toBe(5);
  expect(self.compact).toBe(true);
});

it("uses one large-call list independently of decoder selection, and selects speaking per peer", () => {
  const members = people(30), roster = callRoster(members, [], false);
  expect(roster.compact).toBe(true);
  expect(roster.pictures).toHaveLength(0);
  expect(roster.roster).toHaveLength(30);
  const scope: CallScope = { kind: "scoped", spaceId: "space", channelId: "voice", ready: true };
  const state: ScopedVoiceSpeakers = { spaceId: "space", channelId: "voice",
    speakers: [{ accountId: "1", deviceId: "device" }] };
  expect(callPersonSpeaks(members[1]!, scope, state, [])).toBe(true);
  expect(callPersonSpeaks(members[2]!, scope, state, [])).toBe(false);
  expect(callPersonSpeaks(members[1]!, scope, { ...state, channelId: "other" }, [])).toBe(false);
  expect(callPersonSpeaks(members[1]!, { ...scope, ready: false }, state, [])).toBe(false);
  expect(callPersonSpeaks({ ...members[1]!, muted: true }, scope, state, [])).toBe(false);
});
