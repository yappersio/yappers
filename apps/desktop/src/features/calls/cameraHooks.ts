import { useSyncExternalStore } from "react";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { isCameraShare } from "../screenShare/cameraActions";
import { shareController } from "../screenShare/shareController";
import { screenShareCapabilitiesNow, useScreenShareCapabilities, useShareState } from "../screenShare/useScreenShare";

// Device kinds are listed without asking for permission. A phone always has a camera, and its
// webview may list none until the camera is allowed.
let cameraDevice: boolean | null = isMobileRuntime() ? true : null;
const deviceListeners = new Set<() => void>();
function listCameras() {
  void navigator.mediaDevices?.enumerateDevices().then(
    devices => devices.some(device => device.kind === "videoinput"), () => false,
  ).then(found => {
    if (found === cameraDevice) return;
    cameraDevice = found;
    for (const listener of [...deviceListeners]) listener();
  });
}
function subscribeCameraDevice(listener: () => void) {
  if (deviceListeners.size === 0 && !isMobileRuntime()) {
    listCameras();
    navigator.mediaDevices?.addEventListener("devicechange", listCameras);
  }
  deviceListeners.add(listener);
  return () => {
    deviceListeners.delete(listener);
    if (deviceListeners.size === 0) {
      navigator.mediaDevices?.removeEventListener("devicechange", listCameras);
    }
  };
}
const cameraDeviceSnapshot = () => cameraDevice;

/** Whether a camera is plugged in, `null` until known; it follows devices coming and going. */
export function useCameraDevice(): boolean | null {
  return useSyncExternalStore(subscribeCameraDevice, cameraDeviceSnapshot, cameraDeviceSnapshot);
}

function cameraFacts(
  capabilities: ReturnType<typeof useScreenShareCapabilities>,
  device: boolean | null,
  share: ReturnType<typeof shareController.getState>,
): { available: boolean; on: boolean; busy: boolean } {
  const on = isCameraShare(share);
  return {
    available: (capabilities?.cameraPreset != null && device === true) || on,
    on,
    busy: on
      ? share.phase !== "live" || share.changing
      : share.phase !== "idle" && share.phase !== "live",
  };
}

/** Whether this device sends its camera now, and whether it may: the Camera button's facts. */
export function useCamera(): { available: boolean; on: boolean; busy: boolean } {
  return cameraFacts(useScreenShareCapabilities(), useCameraDevice(), useShareState());
}

/**
 * The same facts without subscribing, for an action that runs after the fact (a missed call's
 * callback): mounting a screen must not start the WebCodecs capability probe at startup.
 */
export function cameraAvailableNow(): boolean {
  return cameraFacts(screenShareCapabilitiesNow(), cameraDevice,
    shareController.getState()).available;
}

/** Whether a call offers Join with camera: this device sends a camera and may stream there. */
export function useCameraJoin(canStream: boolean): boolean {
  return useCamera().available && canStream;
}
