import { useSyncExternalStore } from "react";
import { cameraOn, cameraPublisher } from "../screenShare/publishers";
import { screenShareCapabilitiesNow, useScreenShareCapabilities, useShareState } from "../screenShare/useScreenShare";
import { videoInputStore } from "./videoDevices";

const cameraDeviceSnapshot = () => videoInputStore.getSnapshot().present;

/** Whether a camera is plugged in, `null` until known; it follows devices coming and going. */
export function useCameraDevice(): boolean | null {
  return useSyncExternalStore(videoInputStore.subscribe, cameraDeviceSnapshot, cameraDeviceSnapshot);
}

function cameraFacts(
  capabilities: ReturnType<typeof useScreenShareCapabilities>,
  device: boolean | null,
  share: ReturnType<typeof cameraPublisher.getState>,
): { available: boolean; on: boolean; busy: boolean } {
  const on = cameraOn();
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
  return cameraFacts(useScreenShareCapabilities(), useCameraDevice(), useShareState(cameraPublisher));
}

/**
 * The same facts without subscribing, for an action that runs after the fact (a missed call's
 * callback): mounting a screen must not start the WebCodecs capability probe at startup.
 */
export function cameraAvailableNow(): boolean {
  return cameraFacts(screenShareCapabilitiesNow(), cameraDeviceSnapshot(),
    cameraPublisher.getState()).available;
}

/** Whether a call offers Join with camera: this device sends a camera and may stream there. */
export function useCameraJoin(canStream: boolean): boolean {
  return useCamera().available && canStream;
}
