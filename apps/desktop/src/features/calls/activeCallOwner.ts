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

/** The owner whose call stage is actually held: a ring nobody answered has no panel or media. */
export function heldCallOwner(owner: ReturnType<typeof activeCallOwner>) {
  if (owner === null) return null;
  return owner.kind === "dm" && dmCallHeldStage(owner.call) === null ? null : owner;
}

/** One call's media key: the strip's stage hold, the runtime's session and camera requests. */
export function callRequestKey(
  account: string | null, call: { joinId: string } | { callId: string },
): string {
  return "joinId" in call ? `${account}:voice:${call.joinId}` : `${account}:dm:${call.callId}`;
}
