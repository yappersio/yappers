import type { CallMediaSession } from "./callMediaModel";
import { isOneToOne } from "./callMediaModel";
import type { ScreenShareNotice } from "../screenShare/screenShareNotices";
import type { MessageCatalog } from "../../i18n/types";

interface CaptureDependencies {
  start(current: () => boolean, call: { oneToOne: boolean }): Promise<boolean>;
  stop(): Promise<void>;
  text(): MessageCatalog["screenShare"];
  notify(notice: ScreenShareNotice): void;
}

/** Cancel permission observers immediately; a late capture must pass the same lifetime guard. */
export function startCallCameraCapture(
  subscribe: (changed: () => void) => () => void, current: () => boolean,
  start: (current: () => boolean, call: { oneToOne: boolean }) => Promise<boolean>,
  stop: () => Promise<void>, call: { oneToOne: boolean },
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
  void start(valid, call).finally(() => release()).catch(() => undefined);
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
      const call = { oneToOne: isOneToOne(owner) };
      let stopping: Promise<void> | null = null;
      const stop = () => stopping ??= deps.stop().then(() => undefined).catch(() => undefined);
      stopCapture = stop;
      release = startCallCameraCapture(subscribe, valid, deps.start, stop, call);
    },
    stop() {
      release?.(); release = null;
      if (stopCapture) cleanup = Promise.all([cleanup, stopCapture()]).then(() => undefined);
      stopCapture = null;
    },
  };
}
