import { isCameraShare } from "../screenShare/cameraActions";
import { useScreenShareCapabilities, useShareState } from "../screenShare/useScreenShare";

/** Whether this device sends its camera now, and whether it may: the Camera button's facts. */
export function useCamera(): { available: boolean; on: boolean; busy: boolean } {
  const capabilities = useScreenShareCapabilities();
  const share = useShareState();
  const on = isCameraShare(share);
  return {
    available: (capabilities !== null && capabilities.cameraPreset !== null) || on,
    on,
    busy: on
      ? share.phase !== "live" || share.changing
      : share.phase !== "idle" && share.phase !== "live",
  };
}
