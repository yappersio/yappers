import type { WatchController, WatchEndedReason } from "../screenShare/watchController";
import type { AnnouncedStream, StreamPeer } from "../../bridge/screenShareBridge";

export interface CameraIntent { callId: string; consumed: boolean }
export interface CameraRequest { callId: string; ready: boolean; requested: boolean; granted: boolean }

export function cameraIntentStep(
  previous: CameraIntent | null, request: CameraRequest | null,
  available: boolean | null, cancelled = false,
): { intent: CameraIntent | null; start: boolean } {
  if (request === null) return { intent: null, start: false };
  const intent = previous?.callId === request.callId ? previous
    : { callId: request.callId, consumed: request.ready };
  if (cancelled) return { intent: { ...intent, consumed: true }, start: false };
  if (intent.consumed || !request.requested || !request.ready || available === null) {
    return { intent, start: false };
  }
  return { intent: { ...intent, consumed: true }, start: available && request.granted };
}

/** A full sharer may free a place: ask again after 15 s, doubling to a minute. */
export const fullRetryDelay = (previous: number | null): number =>
  previous === null ? 15_000 : Math.min(previous * 2, 60_000);

export const mediaPeerKey = (peer: StreamPeer): string => `${peer.accountId}:${peer.deviceId}`;

export interface CameraCandidate { sharer: StreamPeer; generation: string | null }

export function cameraPage(
  streams: readonly AnnouncedStream[], participants: readonly StreamPeer[], cap: 1 | 2 | 4,
  page: number, hints: readonly StreamPeer[] = [],
): { streams: CameraCandidate[]; page: number; pages: number } {
  const allowed = new Set(participants.map(mediaPeerKey));
  const candidates = new Map<string, CameraCandidate>();
  for (const peer of hints) {
    const key = mediaPeerKey(peer);
    if (allowed.has(key) && !streams.some(s => mediaPeerKey(s.sharer) === key && s.info.source === "screen")) {
      candidates.set(key, { sharer: { accountId: peer.accountId, deviceId: peer.deviceId }, generation: null });
    }
  }
  for (const stream of streams) {
    if (stream.info.source === "camera" && allowed.has(mediaPeerKey(stream.sharer))) {
      candidates.set(mediaPeerKey(stream.sharer), { sharer: stream.sharer, generation: stream.info.generation });
    }
  }
  const cameras = [...candidates.values()].sort((a, b) =>
    mediaPeerKey(a.sharer).localeCompare(mediaPeerKey(b.sharer)));
  const pages = Math.max(1, Math.ceil(cameras.length / cap));
  const selected = Math.max(0, Math.min(Math.trunc(page), pages - 1));
  return { streams: cameras.slice(selected * cap, (selected + 1) * cap), page: selected, pages };
}

export interface CallMediaSession {
  key: string;
  /** One consent request survives lock/reconnect attachment changes. */
  requestKey: string;
  ready: boolean;
  cancelled: boolean;
  mayShare: boolean;
  granted: boolean;
  requested: boolean;
  available: boolean | null;
  streams: readonly AnnouncedStream[];
  cameraHints?: readonly StreamPeer[];
  prepareReception?(peers: readonly StreamPeer[]): Promise<void>;
  participants: readonly StreamPeer[];
  cap: 1 | 2 | 4;
  synchronizeCamera?(on: boolean): Promise<void>;
  current(): boolean;
}
export interface CameraWatch {
  peer: StreamPeer; generation: string | null; controller: WatchController;
  reason: WatchEndedReason | null;
}
export interface CallMediaSnapshot {
  mode: "cameras" | "screen";
  page: number;
  pages: number;
  cameras: readonly CameraWatch[];
}
