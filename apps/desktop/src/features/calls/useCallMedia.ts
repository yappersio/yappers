import { activeCallOwner } from "./activeCallOwner";
import { useScreenShareCapabilities } from "../screenShare/useScreenShare";
import { useCameraDevice } from "./cameraHooks";
import { screenShareStore } from "../screenShare/screenShareStore";
import { currentSessions } from "../../state/session/currentSession";
import { dmCallStore, useDmCallStore } from "../messages/calls/dmCallStore";
import { scopedVoiceStore, useScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { callMediaRuntime, type CallMediaRuntime } from "./callMediaRuntime";
import type { CallMediaSession, CallMediaSnapshot } from "./callMediaModel";

export function useActiveCallOwner() {
  const voice = useScopedVoiceStore(state => state.voice);
  const pending = useScopedVoiceStore(state => state.pending);
  const voiceAccount = useScopedVoiceStore(state => state.accountId);
  const dm = useDmCallStore(state => state.state);
  const dmPending = useDmCallStore(state => state.pending);
  const dmAccount = useDmCallStore(state => state.accountId);
  return useMemo(() => activeCallOwner(
    { ...scopedVoiceStore.getState(), accountId: voiceAccount, voice, pending },
    { ...dmCallStore.getState(), accountId: dmAccount, state: dm, pending: dmPending },
  ), [voice, pending, voiceAccount, dm, dmPending, dmAccount]);
}

export function useCallMedia(): CallMediaSnapshot {
  return useSyncExternalStore(callMediaRuntime.subscribe, callMediaRuntime.getSnapshot,
    callMediaRuntime.getSnapshot);
}

/** One rule for every call: media is received and captured only for the shown, unlocked account. */
export function callMediaVisible(account: string | null): boolean {
  return document.visibilityState !== "hidden" &&
    currentSessions.getSnapshot()?.accountId === account;
}

/** Stage visibility changes reception, never camera consent or the call's lifetime. */
export function useCallMediaStage(
  requestKey: string | null,
  shown: boolean,
  host: "classic" | "canvas" = "classic",
): "none" | "primary" | "secondary" {
  const [state, setState] = useState<"none" | "primary" | "secondary">("none");
  useEffect(() => {
    const release = requestKey && shown ? callMediaRuntime.holdStage(requestKey, host) : null;
    setState(callMediaRuntime.hostState(requestKey, host));
    return () => { release?.(); setState("none"); };
  }, [requestKey, shown, host]);
  return state;
}

/** Owners supply facts; this binding alone replaces and releases their runtime leases. */
export function bindCallMedia(runtime: CallMediaRuntime,
  read: () => { session: CallMediaSession | null; visible: boolean },
  sources: readonly ((update: () => void) => () => void)[]) {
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
  enabled = true,
): void {
  const capabilities = useScreenShareCapabilities(enabled), device = useCameraDevice();
  const available = useRef<boolean | null>(null);
  available.current = capabilities === null || device === null ? null
    : capabilities.cameraPreset !== null && device;
  const binding = useRef<ReturnType<typeof bindCallMedia> | null>(null);
  useEffect(() => {
    if (!enabled) return undefined;
    const media = bind(() => available.current);
    binding.current = media;
    // Call stores are each binder's own sources (`bindCallMedia`), so no store updates twice.
    const releases = [screenShareStore.subscribe(media.update),
      currentSessions.subscribe(media.update)];
    document.addEventListener("visibilitychange", media.update);
    window.addEventListener("focus", media.update);
    window.addEventListener("pageshow", media.update);
    return () => {
      document.removeEventListener("visibilitychange", media.update);
      window.removeEventListener("focus", media.update);
      window.removeEventListener("pageshow", media.update);
      releases.forEach(release => release()); media.stop(); binding.current = null;
    };
  }, [bind, enabled]);
  useEffect(() => {
    if (enabled) binding.current?.update();
  }, [capabilities, device, enabled]);
}
