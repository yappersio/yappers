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

/** Reception chooses pictures; it must never choose who remains in the participant roster. */
export function callRoster(
  people: readonly VoiceTileModel[], cameras: readonly CameraWatch[], selfOn: boolean,
) {
  const watching = new Map(cameras.map(camera => [mediaPeerKey(camera.peer), camera]));
  const pictures: VoiceTileModel[] = [], roster: VoiceTileModel[] = [];
  for (const person of people) {
    (watching.has(person.key) || (person.isLocal && selfOn) ? pictures : roster).push(person);
  }
  return { pictures, roster, watching,
    compact: pictures.length !== 0 || roster.length > VOICE_STAGE_MAX_TILES };
}

export function callPersonSpeaks(
  person: VoiceTileModel, scope: CallScope,
  scoped: ScopedVoiceSpeakers, dm: readonly string[],
): boolean {
  if (!scope.ready || person.muted || person.deafened) return false;
  return scope.kind === "scoped"
    ? scopedVoiceSpeaksIn(scoped, scope.spaceId, scope.channelId, person.key)
    : dm.includes(person.accountId);
}
