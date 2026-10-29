import { useEffect, useSyncExternalStore } from "react";
import { callMediaRuntime, type CallMediaRuntime, type CallMediaSnapshot } from "./callMediaRuntime";

export function useCallMedia(runtime: CallMediaRuntime = callMediaRuntime): CallMediaSnapshot {
  return useSyncExternalStore(runtime.subscribe, runtime.getSnapshot, runtime.getSnapshot);
}

/** Stage visibility changes reception, never camera consent or the call's lifetime. */
export function useCallMediaStage(shown: boolean): void {
  useEffect(() => {
    callMediaRuntime.setStageShown(shown);
    return () => callMediaRuntime.setStageShown(false);
  }, [shown]);
}
