import type { AnnouncedStream, StreamPeer } from "../../bridge/screenShareBridge";
import type { ScopedVoiceParticipant, ScopedVoiceSpeakers } from "../../bridge/scopedVoiceBridge";
import { VOICE_STAGE_MAX_TILES, voiceTiles, type VoicePeerLink,
  type VoiceTileModel } from "../scopedSpaces/voiceStageModel";
import { scopedVoiceSpeaksIn } from "../scopedSpaces/scopedVoiceModel";
import { mediaPeerKey } from "./callMediaModel";
import type { CameraWatch } from "./callMediaModel";

export type CallScope = ({ kind: "scoped"; spaceId: string; channelId: string } |
  { kind: "dm"; callId: string }) & { ready: boolean };
export const callPeer = (person: StreamPeer): StreamPeer => ({
  accountId: person.accountId, deviceId: person.deviceId,
});

/** `links` are the Space presence's measured links, whose round trips the paths show. */
export function callPeople(
  participants: readonly ScopedVoiceParticipant[], ready: boolean,
  nameOf: (person: ScopedVoiceParticipant) => string,
  live: ReadonlySet<string>, streams: readonly AnnouncedStream[],
  links: ReadonlyMap<string, VoicePeerLink> = NO_LINKS,
): VoiceTileModel[] {
  const screens = new Set(live);
  for (const stream of streams) {
    if (stream.info.source === "screen") screens.add(mediaPeerKey(stream.sharer));
  }
  return voiceTiles(participants, ready, nameOf, links, screens);
}
const NO_LINKS: ReadonlyMap<string, VoicePeerLink> = new Map();

/**
 * The stage's one grid of the same participant cards: a card whose camera shows (a watched
 * camera, or this device's own) wears the picture as its face. One enlarged camera (`focus`, kept
 * only while that camera shows) leaves the grid for the stage above it, and the others stay as a
 * strip. A crowded stage (`list`: a phone, or past the tile limit) keeps the camera cards and lists
 * everyone else in rows. Reception chooses pictures; it never chooses who stays in the call.
 */
export function callLayout(
  people: readonly VoiceTileModel[], cameras: readonly CameraWatch[], selfOn: boolean,
  focus: string | null, list: boolean,
) {
  const watching = new Map(cameras.map(camera => [mediaPeerKey(camera.peer), camera]));
  const video = (person: VoiceTileModel) =>
    watching.has(person.key) || (person.isLocal && selfOn);
  const focused = people.find(person => person.key === focus && video(person)) ?? null;
  const cards: VoiceTileModel[] = [], rows: VoiceTileModel[] = [];
  for (const person of people) {
    if (person === focused) continue;
    (!list || video(person) ? cards : rows).push(person);
  }
  return { watching, focused, cards, rows };
}

/** Whether the stage lists its people in rows: on a phone, or past the tile limit. */
export const callListed = (count: number, mobile: boolean): boolean =>
  mobile || count > VOICE_STAGE_MAX_TILES;

export function callPersonSpeaks(
  person: VoiceTileModel, scope: CallScope,
  scoped: ScopedVoiceSpeakers, dm: readonly string[],
): boolean {
  if (!scope.ready || person.muted || person.deafened) return false;
  return scope.kind === "scoped"
    ? scopedVoiceSpeaksIn(scoped, scope.spaceId, scope.channelId, person.key)
    : dm.includes(person.accountId);
}
