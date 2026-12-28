// The camera's capture strategy (M5; design 4.6 and 4.11): `getUserMedia`, the facing, the flip
// and the upright picture. A publisher of this track never sees a screen; the screen's own module
// is `screenCapture.ts`.
//
//   - The camera is asked for the front one first, about 1280 x 720 inside the main encoding's
//     cap, at the main encoding's frame rate. A phone held upright sends portrait frames, so the
//     cap stands up to the source's orientation.
//   - A flip opens the other camera; the stream continues with the new track, whose first frame
//     is a keyframe.
//   - A refused camera is `capture_denied` (its permission is shown, never a closed picker).
//   - On a desktop the camera chosen in Settings > Voice & video opens instead of the front one.
//     A chosen camera that is gone opens the default one, and the person is told.

import { reportPageMediaError } from "../../bridge/screenShareBridge";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

import type { PresetCapability } from "./capabilityProbe";
import { fitSize, type Size } from "./screenSharePresets";
import type {
  BestFor,
  CameraFacing,
  Captured,
  CaptureContext,
  CaptureStrategy,
  ShareControllerDependencies,
  ShareFailure,
  StartRequest,
} from "./shareController";

/** A camera is a sharp moving picture; it is never a sharp-text screen. */
const CAMERA_HINT = "motion" as const;

function stopStream(stream: MediaStream): void {
  for (const track of stream.getTracks()) track.stop();
}

/** `cap` turned to stand up when `source` is portrait, as a phone held upright sends. */
export function upright(cap: Size, source: Size): Size {
  const portrait = source.height > source.width;
  const tall = cap.height > cap.width;
  return portrait === tall ? cap : { width: cap.height, height: cap.width };
}

/** The other camera. */
export function flipped(facing: CameraFacing): CameraFacing {
  return facing === "user" ? "environment" : "user";
}

export type CameraCaptureDependencies = Pick<
  ShareControllerDependencies,
  "getUserMedia" | "errorCode" | "preferredCamera" | "cameraFallback"
>;

/** A chosen camera that cannot be opened by its id: unplugged, or its id changed. */
function deviceGone(name: string): boolean {
  return name === "NotFoundError" || name === "OverconstrainedError";
}

export function cameraCapture(dependencies: CameraCaptureDependencies): CaptureStrategy {
  const openAt = async (
    facing: CameraFacing,
    cap: Size,
    fps: number,
    deviceId: string | null = null,
  ): Promise<Captured | { ok: false; failure: ShareFailure }> => {
    const longest = Math.max(cap.width, cap.height);
    try {
      const stream = await dependencies.getUserMedia({
        video: {
          ...(deviceId === null
            ? { facingMode: { ideal: facing } }
            : { deviceId: { exact: deviceId } }),
          width: { ideal: cap.width, max: longest },
          height: { ideal: cap.height, max: longest },
          frameRate: { ideal: fps, max: Math.max(fps, 30) },
        },
        audio: false,
      });
      const [track] = stream.getVideoTracks();
      if (track === undefined) {
        stopStream(stream);
        return { ok: false, failure: { reason: "capture_failed", name: "NoVideoTrack" } };
      }
      track.contentHint = CAMERA_HINT;
      const settings = track.getSettings();
      return {
        ok: true,
        stream,
        track,
        size: {
          width: settings.width ?? cap.width,
          height: settings.height ?? cap.height,
        },
        facing,
      };
    } catch (error) {
      const name = error instanceof Error ? error.name : "UnknownError";
      if (deviceId !== null && deviceGone(name)) {
        // The chosen camera is gone: the default one stands in, and the person is told.
        dependencies.cameraFallback?.();
        return openAt(facing, cap, fps);
      }
      reportPageMediaError("camera", error);
      // A refused camera is no closed picker: it is shown.
      if (name === "NotAllowedError" || name === "SecurityError") {
        return { ok: false, failure: { reason: "capture_denied" } };
      }
      return { ok: false, failure: { reason: "capture_failed", name } };
    }
  };

  return {
    track: "camera",
    camera: true,
    cap(preset: PresetCapability, source: Size | null): Size {
      const cap = { width: preset.maxWidth, height: preset.maxHeight };
      return source === null ? cap : upright(cap, source);
    },
    open(_request: StartRequest, preset: PresetCapability): Promise<Captured | { ok: false; failure: ShareFailure }> {
      return openAt(
        "user",
        { width: preset.maxWidth, height: preset.maxHeight },
        preset.frameRate,
        dependencies.preferredCamera?.() ?? null,
      );
    },
    reopen(
      context: CaptureContext,
      preset: PresetCapability,
    ): Promise<Captured | { ok: false; failure: ShareFailure }> {
      const facing = context.facing === null ? "user" : flipped(context.facing);
      return openAt(facing, { width: preset.maxWidth, height: preset.maxHeight }, preset.frameRate);
    },
    async constrain(track: MediaStreamTrack, cap: Size, fps: number): Promise<Size> {
      // A phone reads both sides along its sensor, which lies wide, and turns the frames itself:
      // an upright cap made it cut a wide strip out of the upright picture.
      const asked = isMobileRuntime()
        ? { width: Math.max(cap.width, cap.height), height: Math.min(cap.width, cap.height) }
        : cap;
      await track
        .applyConstraints({
          width: { ideal: asked.width, max: asked.width },
          height: { ideal: asked.height, max: asked.height },
          frameRate: { max: fps },
        })
        .catch(() => undefined);
      const settings = track.getSettings();
      return { width: settings.width ?? cap.width, height: settings.height ?? cap.height };
    },
    encodeSize(source: Size, cap: Size): Size {
      return fitSize(source, upright(cap, source));
    },
    hint(_bestFor: BestFor): "detail" | "motion" {
      return CAMERA_HINT;
    },
  };
}
