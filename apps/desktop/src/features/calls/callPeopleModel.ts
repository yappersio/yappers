import type { AnnouncedStream, StreamPeer } from "../../bridge/screenShareBridge";
import type { ScopedVoiceParticipant, ScopedVoiceSpeakers } from "../../bridge/scopedVoiceBridge";
import { voiceTiles, type VoicePeerLink,
  type VoiceTileModel } from "../scopedSpaces/voiceStageModel";
import { scopedVoiceSpeaksIn } from "../scopedSpaces/scopedVoiceModel";
import { mediaPeerKey } from "./callMediaModel";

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
    if (stream.track === "screen") screens.add(mediaPeerKey(stream.sharer));
  }
  return voiceTiles(participants, ready, nameOf, links, screens);
}
const NO_LINKS: ReadonlyMap<string, VoicePeerLink> = new Map();

export function callPersonSpeaks(
  person: VoiceTileModel, scope: CallScope,
  scoped: ScopedVoiceSpeakers, dm: readonly string[],
): boolean {
  if (!scope.ready || person.muted || person.deafened) return false;
  return scope.kind === "scoped"
    ? scopedVoiceSpeaksIn(scoped, scope.spaceId, scope.channelId, person.key)
    : dm.includes(person.accountId);
}
