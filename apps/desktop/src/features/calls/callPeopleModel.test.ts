import { expect, it } from "vitest";
import type { ScopedVoiceParticipant, ScopedVoiceSpeakers } from "../../bridge/scopedVoiceBridge";
import type { AnnouncedStream } from "../../bridge/screenShareBridge";
import { callColumns, callPeople, callPersonSpeaks, type CallScope } from "./callPeopleModel";

function people(count: number) {
  const peers: ScopedVoiceParticipant[] = Array.from({ length: count }, (_, i) => ({
    accountId: String(i), deviceId: "device", displayName: `Person ${i}`, isLocal: i === 0,
    muted: false, deafened: false, video: i === 1, blocked: false, link: null, sinceMs: i,
  }));
  return callPeople(peers, true, person => person.displayName!, new Set(), []);
}

it("keeps every person in the call, with the camera mark only on the camera a peer announced", () => {
  const participants: ScopedVoiceParticipant[] = Array.from({ length: 5 }, (_, i) => ({
    accountId: String(i), deviceId: "device", displayName: `Person ${i}`, isLocal: i === 0,
    muted: false, deafened: false, video: false, blocked: false, link: null, sinceMs: i,
  }));
  const streams: AnnouncedStream[] = [
    { sharer: { accountId: "1", deviceId: "device" }, track: "camera",
      info: { generation: "1", sound: false, encodings: [] } },
    { sharer: { accountId: "2", deviceId: "device" }, track: "screen",
      info: { generation: "2", sound: true, encodings: [] } },
  ];
  const tiles = callPeople(participants, true, person => person.displayName!, new Set(), streams);
  expect(tiles.map(person => person.accountId)).toEqual(["0", "1", "2", "3", "4"]);
  expect(tiles[1]?.video).toBe(false);
  expect(tiles[1]?.live).toBe(false);
  expect(tiles[2]?.video).toBe(false);
  expect(tiles[2]?.live).toBe(true);
  expect(tiles[3]?.video).toBe(false);
  expect(tiles[3]?.live).toBe(false);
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
