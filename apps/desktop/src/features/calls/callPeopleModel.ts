import type { AnnouncedStream, StreamPeer } from "../../bridge/screenShareBridge";
import type { ScopedVoiceParticipant, ScopedVoiceSpeakers } from "../../bridge/scopedVoiceBridge";
import { voiceTiles, type VoicePeerLink,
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
 * The stage's people and their cameras: a card whose camera shows (a watched camera, or this
 * device's own) wears the picture as its face. One enlarged person (`focus`, kept only while that
 * person is in the call) leaves the grid for the stage above it, and everyone else stays as a
 * strip. Reception chooses pictures; it never chooses who stays in the call.
 */
export function callLayout(
  people: readonly VoiceTileModel[], cameras: readonly CameraWatch[], selfOn: boolean,
  focus: string | null,
) {
  const watching = new Map(cameras.map(camera => [mediaPeerKey(camera.peer), camera]));
  const focused = people.find(person => person.key === focus) ?? null;
  return { watching, focused, cards: people.filter(person => person !== focused) };
}

/** A group call's grid: one, two, then two by two, then three by three before it scrolls. */
export function callColumns(count: number): 1 | 2 | 3 {
  return count <= 1 ? 1 : count <= 4 ? 2 : 3;
}

/** A two-person call shows the big picture and the small one, whatever its scope. */
export function callOneToOne(people: number, screen: boolean): boolean {
  return !screen && people === 2;
}

/** Past a 3 by 3 grid the stage scrolls instead of shrinking every tile. */
export const CALL_GRID_MAX = 9;

export function callPersonSpeaks(
  person: VoiceTileModel, scope: CallScope,
  scoped: ScopedVoiceSpeakers, dm: readonly string[],
): boolean {
  if (!scope.ready || person.muted || person.deafened) return false;
  return scope.kind === "scoped"
    ? scopedVoiceSpeaksIn(scoped, scope.spaceId, scope.channelId, person.key)
    : dm.includes(person.accountId);
}
