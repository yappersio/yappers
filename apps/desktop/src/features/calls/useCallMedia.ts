import { useSyncExternalStore } from "react";
import { callMediaRuntime, type CallMediaRuntime, type CallMediaSnapshot } from "./callMediaRuntime";

export function useCallMedia(runtime: CallMediaRuntime = callMediaRuntime): CallMediaSnapshot {
  return useSyncExternalStore(runtime.subscribe, runtime.getSnapshot, runtime.getSnapshot);
}
