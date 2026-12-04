// The one OS permission step a call start takes (#187): the caller asks before it rings, the
// callee before it joins media, and a Space voice join before it dials. The microphone and the
// camera are the webview's devices, and the native capture behind them uses the same system
// grant, so one `getUserMedia` probe per permission both prompts and answers. The probe's stream
// is stopped at once: it only opens the device long enough for the system to decide, and the
// call's own devices open after it with the grant in place.
//
// macOS (Mac QA 2026-12-04): the app asks the system's grant itself first, so the webview's probe
// never waits on the system's first prompt; when the webview asked first, an allowed microphone
// still left the call on "Allow microphone" until Yappers restarted. Elsewhere that step answers
// "unknown" and the probe asks as before.
//
// A denial is never silent: the microphone's stops the call from starting and the notice opens
// the system settings, while the camera's lets the call go on as a voice call and says so. A
// platform with no media API, or no device of that kind, is not a refusal: the call starts and
// the media's own error (a missing microphone, an unsupported camera) is what the call shows.

import { invoke } from "@tauri-apps/api/core";

import type { MessageCatalog } from "../../i18n/types";
import { callMessages } from "../../i18n/callMessages";
import { toast } from "../../shared/ui/overlay/toast";
import { canOpenAppSettings, openAppSettings } from "../../shared/platform/appSettings";

/** The permission being asked, in the order a video call asks them. */
export type CallPermissionStep = "microphone" | "camera";

export interface CallPermissionOutcome {
  /** The microphone is usable; `false` only when the system refused it. */
  microphone: boolean;
  /** The camera is usable; `false` when it was refused, missing, or a voice call asked none. */
  camera: boolean;
}

export interface CallPermissionRequest {
  /** A video call asks for the microphone and then the camera; a voice call only the microphone. */
  video: boolean;
  /** The permission being asked now, and `null` once the asking ends. */
  onStep(step: CallPermissionStep | null): void;
  /** False once the action was cancelled or its account or activation changed. */
  current(): boolean;
}

/** The system's own answer for a device, asked by the app before the webview's probe. */
export type SystemMediaAccess = "granted" | "denied" | "unknown";

export interface CallPermissionDeps {
  /** Asks the system's grant for `step` where the app asks it itself (macOS); else "unknown". */
  systemAccess(step: CallPermissionStep): Promise<SystemMediaAccess>;
  getUserMedia(constraints: MediaStreamConstraints): Promise<MediaStream>;
  notify(notice: {
    tone: "warning";
    title: string;
    action?: { label: string; onAction(): void };
  }): void;
  /** Opens the system page for `step`; hidden where `canOpenSettings` is false. */
  openSettings(step: CallPermissionStep): void;
  /** Whether this platform has a settings page for the permission; Linux has none. */
  canOpenSettings(): boolean;
  text(): MessageCatalog;
}

/** The permission step as a call start takes it; tests stand in for it. */
export type CallPermissionProbe = (
  request: CallPermissionRequest,
) => Promise<CallPermissionOutcome>;

const productionDeps: CallPermissionDeps = {
  systemAccess: (step) =>
    invoke<SystemMediaAccess>("media_access_request", { kind: step }).catch(
      (): SystemMediaAccess => "unknown",
    ),
  getUserMedia: (constraints) => {
    const media = navigator.mediaDevices;
    return media === undefined
      ? Promise.reject(new Error("media_devices_unavailable"))
      : media.getUserMedia(constraints);
  },
  notify: (notice) => void toast.show(notice),
  openSettings: (step) => openAppSettings(step),
  canOpenSettings: canOpenAppSettings,
  text: callMessages,
};

type Probe = "granted" | "denied" | "unavailable";

/**
 * Asks the system's grant for `step` where the app can, then opens the device just long enough to
 * learn the webview's answer, and releases it. A system refusal asks the webview nothing.
 */
async function probe(deps: CallPermissionDeps, step: CallPermissionStep): Promise<Probe> {
  const constraints: MediaStreamConstraints =
    step === "microphone" ? { audio: true } : { video: true };
  if (await deps.systemAccess(step) === "denied") return "denied";
  try {
    const stream = await deps.getUserMedia(constraints);
    for (const track of stream.getTracks()) track.stop();
    return "granted";
  } catch (error) {
    const name = typeof error === "object" && error !== null && "name" in error
      ? String((error as { name: unknown }).name)
      : "";
    // The system's refusal, and the only answer that blocks a call.
    return name === "NotAllowedError" || name === "SecurityError" ? "denied" : "unavailable";
  }
}

/**
 * Asks for the call's permissions before anything rings or joins. `microphone` is false only
 * when the system refused the microphone: then the call must not start, and the notice says so
 * with Open settings. A refused or missing camera turns a video call into a voice call with its
 * own notice. Every other outcome keeps the call as asked.
 */
export async function requestCallPermissions(
  request: CallPermissionRequest,
  deps: CallPermissionDeps = productionDeps,
): Promise<CallPermissionOutcome> {
  const text = deps.text();
  request.onStep("microphone");
  const microphone = await probe(deps, "microphone");
  if (!request.current()) {
    request.onStep(null);
    return { microphone: false, camera: false };
  }
  if (microphone === "denied") {
    request.onStep(null);
    deps.notify({
      tone: "warning",
      title: text.calls.microphoneDenied,
      action: deps.canOpenSettings()
        ? { label: text.voice.openSettings, onAction: () => deps.openSettings("microphone") }
        : undefined,
    });
    return { microphone: false, camera: false };
  }
  if (!request.video) {
    request.onStep(null);
    return { microphone: true, camera: false };
  }
  request.onStep("camera");
  const camera = await probe(deps, "camera");
  request.onStep(null);
  if (!request.current()) return { microphone: true, camera: false };
  if (camera !== "granted") {
    deps.notify({
      tone: "warning",
      title: text.calls.cameraDeniedVoiceOnly,
      action: deps.canOpenSettings()
        ? { label: text.voice.openSettings, onAction: () => deps.openSettings("camera") }
        : undefined,
    });
  }
  return { microphone: true, camera: camera === "granted" };
}
