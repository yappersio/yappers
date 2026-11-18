// The two publishers of this device (T13; design 4.11): the screen's and the camera's. Each is its
// own share controller, bound to its track, with its own phase, busy flag, encoder and preview.
// They no longer take each other's place: turning the camera on never stops the screen.
//
// The camera's actions are here too, so the call views have one place to ask for the camera.

import { toast } from "../../shared/ui/overlay/toast";
import type { MessageCatalog } from "../../i18n/types";
import { callMessages } from "../../i18n/callMessages";

import {
  CAMERA_QUALITY,
  screenShareCapabilities,
  type ScreenShareCapabilities,
} from "./capabilityProbe";
import {
  createCameraPublisher,
  createScreenPublisher,
  type ShareController,
  type ShareControllerState,
} from "./shareController";

export type { ShareController } from "./shareController";

/** The screen publisher: today's routed instance, native on macOS. */
export const screenPublisher: ShareController = createScreenPublisher();

/** The camera publisher: a second instance of the same controller, bound to its track. */
export const cameraPublisher: ShareController = createCameraPublisher();

/** Whether the camera publisher is starting, live or stopping. */
export function cameraOn(): boolean {
  const state = cameraPublisher.getState();
  return state.phase !== "idle" && state.surface === "camera";
}

/** Whether the screen publisher has a share that is not idle. */
export function screenOn(): boolean {
  const state = screenPublisher.getState();
  return state.phase !== "idle" && state.surface !== "camera";
}

/** Whether either publisher has work: a call's media asks this to stay awake. */
export function publishing(): boolean {
  return screenOn() || cameraOn();
}

/** Follows both publishers; the returned function unsubscribes from both. */
export function subscribePublishers(listener: () => void): () => void {
  const screen = screenPublisher.subscribe(listener);
  const camera = cameraPublisher.subscribe(listener);
  return () => {
    screen();
    camera();
  };
}

export interface CameraActionDependencies {
  share: ShareController;
  capabilities(): Promise<ScreenShareCapabilities>;
  text(): MessageCatalog["screenShare"];
  notify(notice: { tone: "info" | "warning"; title: string }): void;
}

const productionDependencies: CameraActionDependencies = {
  share: cameraPublisher,
  capabilities: () => screenShareCapabilities.load(),
  text: () => callMessages().screenShare,
  notify: (notice) => void toast.show(notice),
};

/** The call the camera was asked in, kept for M5's two-encoding choice; ignored for now. */
let cameraCall: { oneToOne: boolean } | null = null;

/** Turns the camera on. `true` when it is on. */
export async function startCamera(
  current: () => boolean,
  call: { oneToOne: boolean },
  dependencies: CameraActionDependencies = productionDependencies,
): Promise<boolean> {
  cameraCall = call;
  const text = dependencies.text();
  const { share } = dependencies;
  const state = share.getState();
  if (state.phase !== "idle" && state.surface === "camera") return true;
  if (state.phase === "picking" || state.phase === "starting" || state.phase === "stopping") {
    return false;
  }
  const capabilities = await dependencies.capabilities().catch(() => null);
  if (!current()) return false;
  if (capabilities === null || capabilities.cameraPreset === null) {
    dependencies.notify({ tone: "warning", title: text.cameraFailed });
    return false;
  }
  const result = await share.start({ surface: "camera", quality: CAMERA_QUALITY,
    capabilities, current });
  if (!current()) return false;
  if (result.ok) return true;
  switch (result.reason) {
    case "busy":
    case "cancelled":
      break;
    case "capture_denied":
      dependencies.notify({ tone: "warning", title: text.cameraDenied });
      break;
    case "capture_failed":
    case "unsupported":
    case "backend":
      dependencies.notify({ tone: "warning", title: text.cameraFailed });
      break;
  }
  return false;
}

/** The call the camera was last asked in, if any. */
export function cameraCallShape(): { oneToOne: boolean } | null {
  return cameraCall;
}

/** Turns the camera off; nothing to tell, the person asked for it. */
export async function stopCamera(
  dependencies: CameraActionDependencies = productionDependencies,
): Promise<void> {
  if (dependencies.share.getState().phase !== "idle") await dependencies.share.stop();
}

/** Switches between the front and the back camera; the stream goes on. */
export async function flipCamera(
  dependencies: CameraActionDependencies = productionDependencies,
): Promise<void> {
  const state: ShareControllerState = dependencies.share.getState();
  if (state.phase === "idle" || state.surface !== "camera") return;
  const result = await dependencies.share.changeSource();
  if (result.ok || result.reason === "busy" || result.reason === "cancelled") return;
  const text = dependencies.text();
  dependencies.notify({
    tone: "warning",
    title: result.reason === "capture_denied" ? text.cameraDenied : text.cameraFailed,
  });
}
