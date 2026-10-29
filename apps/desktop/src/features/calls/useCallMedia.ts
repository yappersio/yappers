import { activeCallOwner } from "../screenShare/activeCallOwner";
import { useScreenShareCapabilities } from "../screenShare/useScreenShare";
import { screenShareStore } from "../screenShare/screenShareStore";
import { currentSessions } from "../../state/session/currentSession";
import { dmCallStore, useDmCallStore } from "../messages/calls/dmCallStore";
import { scopedVoiceStore, useScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import { useEffect, useMemo, useRef, useSyncExternalStore } from "react";
import { callMediaRuntime, type CallMediaRuntime } from "./callMediaRuntime";
import type { CallMediaSession, CallMediaSnapshot } from "./callMediaModel";

export function useActiveCallOwner() {
  const voice = useScopedVoiceStore(state => state.voice);
  const pending = useScopedVoiceStore(state => state.pending);
  const dm = useDmCallStore(state => state.state);
  const dmPending = useDmCallStore(state => state.pending);
  return useMemo(() => activeCallOwner(
    { ...scopedVoiceStore.getState(), voice, pending },
    { ...dmCallStore.getState(), state: dm, pending: dmPending },
  ), [voice, pending, dm, dmPending]);
}

export function useCallMedia(runtime: CallMediaRuntime = callMediaRuntime): CallMediaSnapshot {
  return useSyncExternalStore(runtime.subscribe, runtime.getSnapshot, runtime.getSnapshot);
}

/** Stage visibility changes reception, never camera consent or the call's lifetime. */
export function useCallMediaStage(requestKey: string | null, shown: boolean): void {
  useEffect(() => requestKey && shown ? callMediaRuntime.holdStage(requestKey) : undefined,
    [requestKey, shown]);
}

/** Owners supply facts; this binding alone replaces and releases their runtime leases. */
export function bindCallMedia(runtime: CallMediaRuntime,
  read: () => { session: CallMediaSession | null; visible: boolean },
  sources: readonly ((update: () => void) => () => void)[] = []) {
  let key: string | null = null;
  let lease: ReturnType<CallMediaRuntime["enter"]> | null = null;
  const update = () => {
    const { session, visible } = read();
    if (key !== (session?.key ?? null)) {
      lease?.release(); lease = null; key = session?.key ?? null;
    }
    if (!session) return;
    runtime.setVisible(visible);
    if (lease) lease.update(session);
    else lease = runtime.enter(session);
  };
  const releases = sources.map(subscribe => subscribe(update));
  update();
  return { update, stop() {
    releases.splice(0).forEach(release => release());
    lease?.release(); lease = null; key = null;
  } };
}

export function useCallMediaBinding(
  bind: (available: () => boolean | null) => ReturnType<typeof bindCallMedia>,
): void {
  const capabilities = useScreenShareCapabilities(), available = useRef<boolean | null>(null);
  available.current = capabilities === null ? null : capabilities.cameraPreset !== null;
  const binding = useRef<ReturnType<typeof bindCallMedia> | null>(null);
  useEffect(() => {
    const media = bind(() => available.current);
    binding.current = media;
    const releases = [screenShareStore.subscribe(media.update),
      currentSessions.subscribe(media.update), dmCallStore.subscribe(media.update),
      scopedVoiceStore.subscribe((next, before) => {
        if (next.voice !== before.voice || next.pending !== before.pending ||
          next.activation !== before.activation) media.update();
      })];
    document.addEventListener("visibilitychange", media.update);
    return () => {
      document.removeEventListener("visibilitychange", media.update);
      releases.forEach(release => release()); media.stop(); binding.current = null;
    };
  }, [bind]);
  useEffect(() => binding.current?.update(), [capabilities]);
}
