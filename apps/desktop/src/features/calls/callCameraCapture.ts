import type { CallMediaSession } from "./callMediaModel";
import type { ScreenShareNotice } from "../screenShare/screenShareNotices";
import type { MessageCatalog } from "../../i18n/types";
import { commandErrorCode } from "../../bridge/commandErrors";

interface CaptureDependencies {
  start(current: () => boolean): Promise<boolean>;
  stop(): Promise<void>;
  text(): MessageCatalog["screenShare"];
  notify(notice: ScreenShareNotice): void;
}

/** Cancel permission observers immediately; a late capture must pass the same lifetime guard. */
export function startCallCameraCapture(
  subscribe: (changed: () => void) => () => void, current: () => boolean,
  start: CaptureDependencies["start"], stop: CaptureDependencies["stop"],
): () => void {
  let active = true;
  const valid = () => active && current();
  const release = (cancel = false) => {
    if (!active) return;
    active = false;
    unsubscribe();
    if (cancel) void stop();
  };
  const unsubscribe = subscribe(() => { if (!valid()) release(true); });
  void start(valid).finally(() => release()).catch(() => undefined);
  return () => release(true);
}

export function createCallCameraCapture(deps: CaptureDependencies,
  subscribe: (changed: () => void) => () => void) {
  let release: (() => void) | null = null;
  let stopCapture: (() => Promise<void>) | null = null;
  let cleanup = Promise.resolve();
  return {
    active: () => stopCapture !== null,
    drained: () => cleanup,
    start(owner: CallMediaSession, valid: () => boolean) {
      let stopping: Promise<void> | null = null;
      const stop = () => stopping ??= Promise.all([
        deps.stop(), owner.synchronizeCamera?.(false),
      ]).then(() => undefined).catch(() => undefined);
      stopCapture = stop;
      release = startCallCameraCapture(subscribe, valid, async current => {
        await cleanup;
        if (current() && owner.synchronizeCamera) {
          try { await owner.synchronizeCamera(true); }
          catch (error) {
            const denied = commandErrorCode(error) === "scoped_no_stream_access";
            if (current()) deps.notify({ tone: "warning", key: "camera-start-failed",
              title: denied ? deps.text().cameraNotAllowed : deps.text().cameraFailed });
            if (stopCapture === stop) {
              stopCapture = null;
              await owner.synchronizeCamera(false).catch(() => undefined);
            }
            return false;
          }
        }
        const started = current() ? await deps.start(current) : false;
        if (!started && stopCapture === stop) {
          stopCapture = null;
          await owner.synchronizeCamera?.(false).catch(() => undefined);
        }
        return started;
      }, stop);
    },
    stop(owner: CallMediaSession | null) {
      release?.(); release = null;
      if (!stopCapture && owner) {
        cleanup = Promise.all([cleanup, owner.synchronizeCamera?.(false)])
          .then(() => undefined).catch(() => undefined);
      }
      if (stopCapture) cleanup = Promise.all([cleanup, stopCapture()]).then(() => undefined);
      stopCapture = null;
    },
  };
}
