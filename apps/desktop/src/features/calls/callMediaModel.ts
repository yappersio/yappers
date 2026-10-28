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

export const mediaPeerKey = (peer: StreamPeer): string => `${peer.accountId}:${peer.deviceId}`;

export function cameraPage(
  streams: readonly AnnouncedStream[], participants: readonly StreamPeer[], cap: 1 | 2 | 4,
  page: number,
): { streams: AnnouncedStream[]; page: number; pages: number } {
  const allowed = new Set(participants.map(mediaPeerKey));
  const cameras = streams.filter(s => s.info.source === "camera" && allowed.has(mediaPeerKey(s.sharer)))
    .sort((a, b) => mediaPeerKey(a.sharer).localeCompare(mediaPeerKey(b.sharer)));
  const pages = Math.max(1, Math.ceil(cameras.length / cap));
  const selected = Math.max(0, Math.min(Math.trunc(page), pages - 1));
  return { streams: cameras.slice(selected * cap, (selected + 1) * cap), page: selected, pages };
}
