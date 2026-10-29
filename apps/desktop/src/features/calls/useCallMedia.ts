import { useEffect, useSyncExternalStore } from "react";
import { callMediaRuntime, type CallMediaRuntime, type CallMediaSession, type CallMediaSnapshot } from "./callMediaRuntime";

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
  read: () => { session: CallMediaSession | null; visible: boolean }) {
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
  update();
  return { update, stop() { lease?.release(); lease = null; key = null; } };
}
