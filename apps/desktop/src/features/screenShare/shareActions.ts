// What the person does to a share that is live, and to a stream they want to watch (T13, SS5 and
// SS6): the answers of the controllers turned into words, in a toast. Going live has its own
// dialog, which shows a refusal in its feedback slot (`GoLiveDialog.tsx`).
//
//   - Stopping, and changing the source or the quality, are one action at a time: the controller
//     answers `busy` to a second one while the first runs, and that is no news.
//   - A picker that is cancelled is nothing to tell.

import {
  openScreenRecordingSettings,
  type ShareQuality,
  type StreamPeer,
} from "../../bridge/screenShareBridge";
import type { MessageCatalog } from "../../i18n/types";
import { toast } from "../../shared/ui/overlay/toast";
import { callMessages } from "../calls/callMessages";

import { callMediaRuntime } from "../calls/callMediaRuntime";
import { isCameraShare } from "./cameraActions";

import { watchFailureText } from "./screenShareNotices";
import { shareController, type ShareController, type ShareResult } from "./shareController";
import { watchController, type WatchController } from "./watchController";

type Text = MessageCatalog["screenShare"];

/** What the actions reach beyond the controllers; the tests pass fakes. */
export interface ShareActionDependencies {
  share: ShareController;
  watch: WatchController;
  text(): Text;
  notify(notice: {
    tone: "info" | "warning";
    title: string;
    action?: { label: string; onAction(): void };
  }): void;
  /** Opens where macOS allows Hub to record the screen. */
  openCaptureSettings(): void;
}

const productionDependencies: ShareActionDependencies = {
  share: shareController,
  watch: watchController,
  text: () => callMessages().screenShare,
  notify: (notice) => void toast.show(notice),
  openCaptureSettings: () => void openScreenRecordingSettings().catch(() => undefined),
};

/** Opens the picker again; the stream goes on with the new source. */
export async function changeShareSource(
  dependencies: ShareActionDependencies = productionDependencies,
): Promise<ShareResult> {
  const result = await dependencies.share.changeSource();
  if (result.ok) return result;
  const text = dependencies.text();
  switch (result.reason) {
    case "busy":
    case "cancelled":
      break;
    case "backend":
      dependencies.notify({ tone: "warning", title: text.startFailure("backend", result.code) });
      break;
    case "capture_failed":
    case "unsupported":
      dependencies.notify({ tone: "warning", title: text.changeSourceFailed });
      break;
    case "capture_denied":
      dependencies.notify({
        tone: "warning",
        title: text.captureDenied,
        action: { label: text.openSettings, onAction: dependencies.openCaptureSettings },
      });
      break;
  }
  return result;
}

/** Reconfigures the encoder; viewers get a keyframe and nobody rejoins. */
export async function changeShareQuality(
  quality: ShareQuality,
  dependencies: ShareActionDependencies = productionDependencies,
): Promise<ShareResult> {
  const result = await dependencies.share.setQuality(quality);
  if (!result.ok && (result.reason === "unsupported" || result.reason === "backend")) {
    dependencies.notify({ tone: "warning", title: dependencies.text().qualityFailed });
  }
  return result;
}

/** Turns the share's sound on or off; viewers hear of it with the stream's info. */
export async function changeShareSound(
  on: boolean,
  dependencies: ShareActionDependencies = productionDependencies,
): Promise<ShareResult> {
  const result = await dependencies.share.setSound(on);
  if (!result.ok && (result.reason === "unsupported" || result.reason === "backend")) {
    dependencies.notify({ tone: "warning", title: dependencies.text().soundFailed });
  }
  return result;
}

/** Stops the share; nothing to tell, the person asked for it. */
export function stopShare(
  dependencies: ShareActionDependencies = productionDependencies,
): Promise<void> {
  return dependencies.share.stop();
}

/**
 * Watches `sharer`, telling a refusal. `true` when the watch is going; `false` when it was refused
 * or taken back (a later click on another stream, a stop).
 */
export async function startWatching(
  sharer: StreamPeer,
  dependencies: ShareActionDependencies = productionDependencies,
): Promise<boolean> {
  if (dependencies === productionDependencies && callMediaRuntime.active()) {
    return callMediaRuntime.watchScreen(sharer);
  }
  const result = await dependencies.watch.watch(sharer);
  if (result.ok) return true;
  const message = watchFailureText(dependencies.text(), result);
  if (message !== null) dependencies.notify({ tone: "warning", title: message });
  return false;
}

/** Stops watching; nothing to tell. */
export function stopWatching(
  dependencies: ShareActionDependencies = productionDependencies,
): Promise<void> {
  if (dependencies === productionDependencies && callMediaRuntime.active()) {
    callMediaRuntime.showCameras();
    return callMediaRuntime.settled();
  }
  return dependencies.watch.stop();
}

/** Consume camera consent before the screen picker, including pending permission. */
export async function prepareScreenShare(
  dependencies: ShareActionDependencies = productionDependencies,
): Promise<void> {
  const camera = isCameraShare(dependencies.share.getState());
  if (dependencies === productionDependencies && callMediaRuntime.active()) {
    await callMediaRuntime.cameraOff();
  } else if (camera) await dependencies.share.stop();
  if (camera) dependencies.notify({ tone: "info", title: dependencies.text().cameraStoppedForScreen });
}
