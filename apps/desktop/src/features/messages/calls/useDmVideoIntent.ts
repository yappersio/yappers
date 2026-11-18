import { activeCallOwner, callRequestKey } from "../../calls/activeCallOwner";
import { scopedVoiceStore } from "../../scopedSpaces/scopedVoiceStore";
import { bindCallMedia, callMediaVisible, useCallMediaBinding } from "../../calls/useCallMedia";
import { callMediaRuntime, type CallMediaRuntime } from "../../calls/callMediaRuntime";
import type { CallMediaSession } from "../../calls/callMediaModel";
import { screenShareStore } from "../../screenShare/screenShareStore";
import { dmCallStore, useDmCallStore, type DmCallStore } from "./dmCallStore";

/** The call store supplies consent; the shared owner alone consumes it and owns media. */
export function bindDmCallMedia(
  store: DmCallStore, runtime: CallMediaRuntime,
  facts: () => Pick<CallMediaSession, "streams" | "available"> & { visible: boolean },
) {
  return bindCallMedia(runtime, () => {
    const session = store.getState(), call = session.state.call;
    const owner = activeCallOwner(scopedVoiceStore.getState(), session);
    if (!call || !session.current() || owner?.kind !== "dm") {
      return { session: null, visible: false };
    }
    const ownerKey =
      `${session.accountId}:${session.activation}:${session.state.owner?.callSession}`;
    const key = `${ownerKey}:${call.callId}`;
    const now = facts();
    const cancelled = session.pending === "hangUp" || session.pending === "decline" ||
      session.outgoing?.cancelled === true;
    const streams = now.streams.filter(stream => stream.sharer.accountId === call.peerAccountId);
    const self = { accountId: session.accountId ?? "", deviceId: "self" };
    const descriptor: CallMediaSession = {
      cancelled, key, requestKey: callRequestKey(session.accountId, call),
      ready: call.phase === "in_call" && !cancelled && !session.state.permissionPending,
      mayShare: !cancelled,
      requested: call.video,
      granted: call.video && !session.state.permissionPending &&
        (call.direction === "outgoing" || session.state.cameraOnAccept),
      available: now.available, streams, kind: "dm", self,
      participants: [self, ...streams.map(stream => stream.sharer)],
      current: () => {
        const now = store.getState();
        return now.current() && now.activation === session.activation &&
          now.state.call?.callId === call.callId && now.state.call.phase === "in_call" &&
          now.pending !== "hangUp" && now.pending !== "decline" && !now.outgoing?.cancelled;
      },
    };
    return { session: descriptor, visible: now.visible };
  }, [store.subscribe, update => scopedVoiceStore.subscribe((next, before) => {
    if (next.voice !== before.voice) update();
  })]);
}

function bindDmMedia(available: () => boolean | null) {
  return bindDmCallMedia(dmCallStore, callMediaRuntime, () => ({
    streams: screenShareStore.getState().state.streams, available: available(),
    visible: callMediaVisible(dmCallStore.getState().accountId),
  }));
}

export function useDmVideoIntent(): void {
  const active = useDmCallStore(state =>
    state.state.mediaActive === true || state.state.call?.phase === "in_call");
  useCallMediaBinding(bindDmMedia, active);
}
