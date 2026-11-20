// The screen's capture strategy (M5; design 4.11): `getDisplayMedia`, the system picker and the
// size check. A publisher of this track never sees the call's camera; the camera's own module is
// `cameraCapture.ts`.
//
//   - A video device (a camera, or a virtual one such as OBS Virtual Camera) is streamed as this
//     track too: `getUserMedia` opens the chosen device at the share's quality, kept within what
//     the device reports it can do (`getCapabilities`), and the rest is a screen share's.
//
//   - The picker is armed with the host before `getDisplayMedia` and disarmed once it settled,
//     whichever way.
//   - The capture is asked for the preset's cap. When the delivered size is already inside it,
//     that size is the encode size; a capture that ignores the cap is asked again with
//     `applyConstraints` and checked with `getSettings`. Only a capture that still ignores it is
//     fitted to the cap, and the encode worker logs that fallback.

import { reportPageMediaError } from "../../bridge/screenShareBridge";

import type { PresetCapability } from "./capabilityProbe";
import { contentHintFor, fitSize, type Size } from "./screenSharePresets";
import type {
  BestFor,
  Captured,
  CaptureContext,
  CaptureFailure,
  CaptureStrategy,
  ShareControllerDependencies,
  ShareFailure,
  StartRequest,
} from "./shareController";

/** A closed picker is a `NotAllowedError` (or an abort); anything else is a real failure. */
export function classifyCaptureError(error: unknown): CaptureFailure {
  const name = error instanceof Error ? error.name : "UnknownError";
  if (name === "NotAllowedError" || name === "AbortError") return { reason: "cancelled" };
  return { reason: "capture_failed", name };
}

/** The size the track reports, or `fallback`. */
export function deliveredSize(track: MediaStreamTrack, fallback: Size): Size {
  const settings = track.getSettings();
  return { width: settings.width ?? fallback.width, height: settings.height ?? fallback.height };
}

/**
 * The size the capture settles on. Chromium can return no size for a moment
 * after a window capture starts; the fallback is the asked cap, and the
 * encoder would then be set to the cap and scale every frame. Wait until the
 * track reports a size that holds across two reads.
 */
async function settledSize(track: MediaStreamTrack, fallback: Size): Promise<Size> {
  const first = track.getSettings();
  let size = deliveredSize(track, fallback);
  if (first.width !== undefined && first.height !== undefined) {
    return size;
  }
  for (let attempt = 0; attempt < 20; attempt += 1) {
    await new Promise((resolve) => setTimeout(resolve, attempt === 0 ? 0 : 25));
    const settings = track.getSettings();
    const next = deliveredSize(track, size);
    if (
      settings.width !== undefined &&
      settings.height !== undefined &&
      next.width === size.width &&
      next.height === size.height
    ) {
      return next;
    }
    size = next;
  }
  return size;
}

/** Whether `size` fits inside `cap`. */
export function insideCap(size: Size, cap: Size): boolean {
  return size.width <= cap.width && size.height <= cap.height;
}

/** `size` with even sides: a 4:2:0 frame has none odd. */
function evenSize(size: Size): Size {
  return {
    width: Math.max(2, Math.floor(size.width / 2) * 2),
    height: Math.max(2, Math.floor(size.height / 2) * 2),
  };
}

function stopStream(stream: MediaStream): void {
  for (const track of stream.getTracks()) track.stop();
}

export type ScreenCaptureDependencies = Pick<
  ShareControllerDependencies,
  "arm" | "disarm" | "getDisplayMedia" | "getUserMedia"
>;

/** A video device refused by the system is no closed picker: it is shown, like the camera's. */
export function classifyDeviceError(error: unknown): CaptureFailure {
  const name = error instanceof Error ? error.name : "UnknownError";
  if (name === "NotAllowedError" || name === "SecurityError") return { reason: "capture_denied" };
  return { reason: "capture_failed", name };
}

/** What a video device is first asked for: that device, near the share's size and rate. */
export function deviceConstraints(deviceId: string, cap: Size, fps: number): MediaTrackConstraints {
  return {
    deviceId: { exact: deviceId },
    width: { ideal: cap.width },
    height: { ideal: cap.height },
    frameRate: { ideal: fps },
  };
}

/** `wanted` kept inside a device's reported `[min, max]`. */
function within(wanted: number, range: ULongRange | DoubleRange | undefined): number {
  const max = range?.max ?? wanted;
  const min = range?.min ?? 0;
  return Math.max(min, Math.min(wanted, max));
}

/**
 * The share's cap and rate as far as the device can give them: never above the share's
 * quality, never outside the device's own range. `null` capabilities change nothing.
 */
export function deviceFit(
  cap: Size,
  fps: number,
  capabilities: MediaTrackCapabilities | null,
): { size: Size; fps: number } {
  return {
    size: {
      width: within(cap.width, capabilities?.width),
      height: within(cap.height, capabilities?.height),
    },
    fps: within(fps, capabilities?.frameRate),
  };
}

export function screenCapture(dependencies: ScreenCaptureDependencies): CaptureStrategy {
  const openAt = async (
    surface: "monitor" | "window",
    cap: Size,
    fps: number,
    bestFor: BestFor,
  ): Promise<Captured | { ok: false; failure: ShareFailure }> => {
    try {
      await dependencies.arm();
    } catch (error) {
      return {
        ok: false,
        failure: { reason: "backend", code: errorCodeOf(error) },
      };
    }
    try {
      const stream = await dependencies.getDisplayMedia({
        video: {
          displaySurface: surface,
          frameRate: { ideal: fps, max: fps },
          width: { max: cap.width },
          height: { max: cap.height },
        },
        audio: false,
      });
      const [track] = stream.getVideoTracks();
      if (track === undefined) {
        stopStream(stream);
        return { ok: false, failure: { reason: "capture_failed", name: "NoVideoTrack" } };
      }
      track.contentHint = contentHintFor(bestFor);
      return { ok: true, stream, track, size: await settledSize(track, cap), facing: null };
    } catch (error) {
      reportPageMediaError("screen", error);
      return { ok: false, failure: classifyCaptureError(error) };
    } finally {
      await dependencies.disarm().catch(() => undefined);
    }
  };

  const openDevice = async (
    deviceId: string | null,
    cap: Size,
    fps: number,
    bestFor: BestFor,
  ): Promise<Captured | { ok: false; failure: ShareFailure }> => {
    if (deviceId === null) {
      return { ok: false, failure: { reason: "capture_failed", name: "NotFoundError" } };
    }
    try {
      const stream = await dependencies.getUserMedia({
        video: deviceConstraints(deviceId, cap, fps),
        audio: false,
      });
      const [track] = stream.getVideoTracks();
      if (track === undefined) {
        stopStream(stream);
        return { ok: false, failure: { reason: "capture_failed", name: "NoVideoTrack" } };
      }
      track.contentHint = contentHintFor(bestFor);
      const capabilities =
        typeof track.getCapabilities === "function" ? track.getCapabilities() : null;
      const fit = deviceFit(cap, fps, capabilities);
      await track
        .applyConstraints({
          width: { ideal: fit.size.width, max: fit.size.width },
          height: { ideal: fit.size.height, max: fit.size.height },
          frameRate: { ideal: fit.fps, max: fit.fps },
        })
        .catch(() => undefined);
      return { ok: true, stream, track, size: await settledSize(track, cap), facing: null };
    } catch (error) {
      reportPageMediaError("camera", error);
      return { ok: false, failure: classifyDeviceError(error) };
    }
  };

  return {
    track: "screen",
    camera: false,
    cap(preset: PresetCapability): Size {
      return { width: preset.maxWidth, height: preset.maxHeight };
    },
    open(
      request: StartRequest,
      preset: PresetCapability,
    ): Promise<Captured | { ok: false; failure: ShareFailure }> {
      const surface = request.surface ?? "monitor";
      if (surface === "device") {
        return openDevice(
          request.deviceId ?? null,
          { width: preset.maxWidth, height: preset.maxHeight },
          preset.frameRate,
          request.bestFor ?? "motion",
        );
      }
      return openAt(
        surface,
        { width: preset.maxWidth, height: preset.maxHeight },
        preset.frameRate,
        request.bestFor ?? "text",
      );
    },
    reopen(
      context: CaptureContext,
      preset: PresetCapability,
    ): Promise<Captured | { ok: false; failure: ShareFailure }> {
      if (context.surface === "device") {
        return openDevice(
          context.deviceId,
          { width: preset.maxWidth, height: preset.maxHeight },
          preset.frameRate,
          context.bestFor,
        );
      }
      return openAt(
        context.surface,
        { width: preset.maxWidth, height: preset.maxHeight },
        preset.frameRate,
        context.bestFor,
      );
    },
    async constrain(track: MediaStreamTrack, cap: Size, fps: number): Promise<Size> {
      await track
        .applyConstraints({
          width: { ideal: cap.width, max: cap.width },
          height: { ideal: cap.height, max: cap.height },
          frameRate: { max: fps },
        })
        .catch(() => undefined);
      return evenSize(deliveredSize(track, cap));
    },
    encodeSize(source: Size, cap: Size): Size {
      return insideCap(source, cap) ? evenSize(source) : fitSize(source, cap);
    },
    hint(bestFor: BestFor): "detail" | "motion" {
      return bestFor === "motion" ? "motion" : "detail";
    },
  };
}

/** The backend's error code, when a dependency throws one. */
function errorCodeOf(error: unknown): string {
  const code = (error as { code?: unknown } | null)?.code;
  return typeof code === "string" ? code : "backend_unavailable";
}
