import { useEffect, useRef } from "react";
import { currentSessions } from "../../../state/session/currentSession";
import { callMediaRuntime, type CallMediaRuntime, type CallMediaSession } from "../../calls/callMediaRuntime";
import { screenShareStore } from "../../screenShare/screenShareStore";
import { useScreenShareCapabilities } from "../../screenShare/useScreenShare";
import { dmCallStore, type DmCallStore } from "./dmCallStore";

/** The call store supplies consent; the shared owner alone consumes it and owns media. */
export function bindDmCallMedia(
  store: DmCallStore, runtime: CallMediaRuntime,
  facts: () => Pick<CallMediaSession, "streams" | "available"> & { visible: boolean },
) {
  let key: string | null = null;
  let lease: ReturnType<CallMediaRuntime["enter"]> | null = null;
  const update = () => {
    const session = store.getState(), call = session.state.call;
    const nextKey = call && session.current()
      ? `${session.accountId}:${session.activation}:${session.state.owner?.callSession}:${call.callId}`
      : null;
    if (key !== nextKey) { lease?.release(); lease = null; key = nextKey; }
    if (call === null || key === null) return;
    const now = facts();
    const cancelled = session.pending === "hangUp" || session.pending === "decline" ||
      session.outgoing?.cancelled === true;
    const streams = now.streams.filter(stream => stream.sharer.accountId === call.peerAccountId);
    const descriptor: CallMediaSession = {
      key, requestKey: `${session.accountId}:dm:${call.callId}`, ready: call.phase === "in_call" && !cancelled, mayShare: !cancelled,
      requested: call.video,
      granted: call.video && (call.direction === "outgoing" || session.state.cameraOnAccept),
      available: now.available, streams, participants: streams.map(stream => stream.sharer), cap: 1,
      current: () => {
        const now = store.getState();
        return now.current() && now.activation === session.activation &&
          now.state.call?.callId === call.callId && now.state.call.phase === "in_call" &&
          now.pending !== "hangUp" && now.pending !== "decline" && !now.outgoing?.cancelled;
      },
    };
    runtime.setVisible(now.visible);
    if (lease) lease.update(descriptor);
    else lease = runtime.enter(descriptor);
    if (cancelled) void runtime.cameraOff();
  };
  let unsubscribe = store.subscribe(update);
  update();
  return { update, stop() { unsubscribe(); unsubscribe = () => {}; lease?.release(); lease = null; } };
}

export function useDmVideoIntent(): void {
  const capabilities = useScreenShareCapabilities();
  const available = useRef<boolean | null>(null);
  available.current = capabilities === null ? null : capabilities.cameraPreset !== null;
  const binding = useRef<ReturnType<typeof bindDmCallMedia> | null>(null);
  useEffect(() => {
    const media = bindDmCallMedia(dmCallStore, callMediaRuntime, () => ({
      streams: screenShareStore.getState().state.streams, available: available.current,
      visible: document.visibilityState !== "hidden" && currentSessions.getSnapshot() !== null,
    }));
    binding.current = media;
    const streams = screenShareStore.subscribe(media.update);
    const session = currentSessions.subscribe(media.update);
    document.addEventListener("visibilitychange", media.update);
    return () => {
      document.removeEventListener("visibilitychange", media.update);
      streams(); session(); media.stop(); binding.current = null;
    };
  }, []);
  useEffect(() => binding.current?.update(), [capabilities]);
}
