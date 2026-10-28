import { useEffect } from "react";

import { startCamera } from "../../screenShare/cameraActions";
import { useScreenShareCapabilities } from "../../screenShare/useScreenShare";
import { dmCallStore, useDmCallStore } from "./dmCallStore";

/** Shared by phone and desktop; consume before capture can await or an effect can run again. */
export function useDmVideoIntent(): void {
  const capabilities = useScreenShareCapabilities();
  const call = useDmCallStore((session) => session.state.call);
  const cancelled = useDmCallStore((session) =>
    session.outgoing?.cancelled === true || session.pending === "hangUp" ||
    session.pending === "decline",
  );
  useEffect(() => {
    const session = dmCallStore.getState();
    if (!session.current()) return;
    const available = capabilities === null ? null : capabilities.cameraPreset !== null;
    if (!session.takeVideoIntent(available, cancelled)) return;
    const current = () => {
      const now = dmCallStore.getState();
      return now.current() && now.activation === session.activation &&
        now.state.call?.callId === call?.callId && now.state.call?.phase === "in_call" &&
        now.pending !== "hangUp";
    };
    void startCamera(undefined, current);
  }, [call, capabilities, cancelled]);
}
