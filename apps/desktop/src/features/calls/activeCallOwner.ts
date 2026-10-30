import type { ScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import type { DmCallStore } from "../messages/calls/dmCallStore";
import { dmCallHeldStage } from "../messages/calls/dmCallModel";

/** A held DM owns media; an incoming ring cannot displace joined Space/group voice. */
export function activeCallOwner(
  scoped: ReturnType<ScopedVoiceStore["getState"]>,
  dm: ReturnType<DmCallStore["getState"]>,
) {
  const call = dm.state.call;
  if (call && dmCallHeldStage(call) !== null) return { kind: "dm", state: dm, call } as const;
  const channel = scoped.voice?.channel;
  if (channel && scoped.voice) {
    return { kind: "scoped", state: scoped, voice: scoped.voice, channel } as const;
  }
  return call ? { kind: "dm", state: dm, call } as const : null;
}

/** One call's media key: the strip's stage hold, the runtime's session and camera requests. */
export function callRequestKey(
  account: string | null, call: { joinId: string } | { callId: string },
): string {
  return "joinId" in call ? `${account}:voice:${call.joinId}` : `${account}:dm:${call.callId}`;
}
