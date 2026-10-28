import { useEffect } from "react";

import { startCamera, stopCamera } from "../../screenShare/cameraActions";
import { useScreenShareCapabilities } from "../../screenShare/useScreenShare";
import { dmCallStore, useDmCallStore, type DmCallStore } from "./dmCallStore";

/** Permission can remain pending after the call; its observer must not. */
export function startDmVideoCapture(
  store: DmCallStore,
  available: boolean | null,
  start: (current: () => boolean) => Promise<boolean> = startCamera,
  stop: () => Promise<void> = stopCamera,
): (() => void) | undefined {
  const session = store.getState(), callId = session.state.call?.callId;
  if (!session.current() || !session.takeVideoIntent(available)) return;
  let active = true;
  const current = () => {
    const now = store.getState();
    return active && now.current() && now.activation === session.activation &&
      now.state.call?.callId === callId && now.state.call?.phase === "in_call" &&
      now.pending !== "hangUp";
  };
  function release(cancel = false) {
    if (!active) return;
    active = false;
    unsubscribe();
    if (cancel) void stop();
  }
  const unsubscribe = store.subscribe(() => { if (!current()) release(true); });
  void start(current).finally(release);
  return () => release(true);
}

/** Shared by phone and desktop; consume before capture can await or an effect can run again. */
export function useDmVideoIntent(): void {
  const capabilities = useScreenShareCapabilities();
  const call = useDmCallStore((session) => session.state.call);
  const activation = useDmCallStore((session) => session.activation);
  const cameraOnAccept = useDmCallStore((session) => session.state.cameraOnAccept);
  const available = capabilities === null ? null : capabilities.cameraPreset !== null;
  useEffect(() => startDmVideoCapture(dmCallStore, available),
    [call?.callId, call?.phase, activation, available, cameraOnAccept]);
}
