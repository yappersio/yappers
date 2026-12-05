// What a voice call's status line says (panel, call strip, home card): "Voice connected" only
// while it is true. The device being offline, or the call's links being down or reconnecting,
// turns it to "Connection lost, reconnecting" until they recover. Pure.

import type { ScopedVoiceCallNotice } from "../../bridge/scopedVoiceBridge";

export type VoiceStatusKind = "joining" | "reconnecting" | "no_audio" | "connected";

/** The call notices that mean the call's connection is not working now. */
export function callConnectionLost(notice: ScopedVoiceCallNotice | null): boolean {
  return notice === "reconnecting" || notice === "links_down" || notice === "connection_lost";
}

export function voiceStatusKind(input: {
  joining: boolean;
  offline: boolean;
  notice: ScopedVoiceCallNotice | null;
  mediaError: string | null;
}): VoiceStatusKind {
  if (input.joining) return "joining";
  if (input.offline || callConnectionLost(input.notice)) return "reconnecting";
  return input.mediaError !== null ? "no_audio" : "connected";
}
