// What the Go Live modal offers and remembers (T13, SS6; `docs/design/screen-share.md`, "Presets"
// and "Sharing"). Pure of React, the bridge and the webview: the capability probe's answer and the
// host's settings come in as arguments, and the last choice is kept through a storage handed in.
//
//   - A preset with no encoder on this device is not offered (`capabilityProbe.ts`).
//   - Privacy mode sends every path through relays: it offers 720p and 1080p, at 15 or 30 fps, and
//     starts at 720p30. Nothing above that is offered, however good the encoder.
//   - The choice a person made last is kept per device. It comes back only as far as it is still
//     offered: a preset the device or privacy mode no longer allows becomes the nearest one that
//     is, never a silent failure at "Go live".
//   - "Include sound" (SS7) is on by default and kept with the rest; it only counts where the
//     host can capture the system's sound, and the modal shows it only there.
//   - A video device (a camera, OBS Virtual Camera) is the third source. Its presets are the
//     page encoder's (`devicePresets`); the device last streamed is kept with the rest and comes
//     back while it is plugged in, else the camera chosen for calls, else the first one listed.

import {
  SHARE_FRAME_RATES,
  SHARE_RESOLUTIONS,
  type ShareFrameRate,
  type ShareQuality,
  type ShareResolution,
} from "../../bridge/screenShareBridge";

import type { ScreenShareSettings } from "../../bridge/screenShareBridge";

import {
  presetsFor,
  type PresetCapability,
  type ScreenShareCapabilities,
} from "./capabilityProbe";
import type { BestFor, ShareSurface } from "./shareController";

export const SHARE_SURFACES: readonly ShareSurface[] = ["monitor", "window", "device"];

export interface GoLiveChoice {
  surface: ShareSurface;
  /** The video device last streamed, `null` when none was. */
  deviceId: string | null;
  quality: ShareQuality;
  /** Smooth motion (games, video) or sharp text (documents, code). */
  bestFor: BestFor;
  /** Include the sound the system plays. */
  sound: boolean;
}

/** Discord's default, and the design's: 1080p at 30 fps, Smooth motion. */
export const DEFAULT_QUALITY: ShareQuality = {
  resolution: "p1080",
  frameRate: 30,
  bestFor: "motion",
};

/** A stream carries its sound unless the person turned it off. */
export const DEFAULT_SOUND = true;

export const BEST_FOR_VALUES: readonly BestFor[] = ["motion", "text"];

/**
 * The Best for choice a frame rate implies: Smooth motion at 60 fps, Sharp text at 15, and at
 * 30 fps the last choice (Smooth motion the first time).
 */
export function bestForForFrameRate(frameRate: ShareFrameRate, last: BestFor | null): BestFor {
  if (frameRate === 60) return "motion";
  if (frameRate === 15) return "text";
  return last ?? "motion";
}

/** Privacy mode starts lower: every viewer is reached through a relay. */
export const PRIVACY_DEFAULT_QUALITY: ShareQuality = {
  resolution: "p720",
  frameRate: 30,
  bestFor: "motion",
};

const PRIVACY_RESOLUTIONS: readonly ShareResolution[] = ["p720", "p1080"];
const PRIVACY_MAX_FRAME_RATE: ShareFrameRate = 30;

/**
 * `capabilities` with the host's fresh word on how many viewers each preset feeds directly: the
 * probe keeps what it found once, while privacy mode (and so the estimate) can change any time.
 */
export function withHostEstimates(
  capabilities: ScreenShareCapabilities,
  settings: Pick<ScreenShareSettings, "presets">,
): ScreenShareCapabilities {
  const estimated = (preset: PresetCapability): PresetCapability => {
    const host = settings.presets.find(
      (each) => each.resolution === preset.resolution && each.frameRate === preset.frameRate,
    );
    return host === undefined ? preset : { ...preset, directViewers: host.directViewers };
  };
  return {
    ...capabilities,
    presets: capabilities.presets.map(estimated),
    devicePresets: capabilities.devicePresets?.map(estimated),
  };
}

/** Whether this device streams a video device: a preset takes it. */
export function offersVideoDevice(capabilities: ScreenShareCapabilities): boolean {
  return (capabilities.devicePresets ?? []).some((preset) => preset.encoder !== null);
}

/**
 * Whether this device can go live at all: it captures its screen, or streams a video device
 * (Linux's WebKitGTK streams a camera but captures no screen in the page).
 */
export function canGoLive(capabilities: ScreenShareCapabilities): boolean {
  return capabilities.canCapture || offersVideoDevice(capabilities);
}

/**
 * The presets a person may pick for `surface`: those an encoder takes here, within privacy
 * mode's limits.
 */
export function offeredPresets(
  capabilities: ScreenShareCapabilities,
  privacyMode: boolean,
  surface: ShareSurface = "monitor",
): PresetCapability[] {
  return presetsFor(capabilities, surface === "device" ? "device" : "screen").filter(
    (preset) =>
      preset.encoder !== null &&
      (!privacyMode ||
        (PRIVACY_RESOLUTIONS.includes(preset.resolution) &&
          preset.frameRate <= PRIVACY_MAX_FRAME_RATE)),
  );
}

/** The resolutions with at least one offered frame rate, smallest first. */
export function offeredResolutions(offered: readonly PresetCapability[]): ShareResolution[] {
  return SHARE_RESOLUTIONS.filter((resolution) =>
    offered.some((preset) => preset.resolution === resolution),
  );
}

/** The frame rates offered at `resolution`, lowest first. */
export function offeredFrameRates(
  offered: readonly PresetCapability[],
  resolution: ShareResolution,
): ShareFrameRate[] {
  return SHARE_FRAME_RATES.filter((frameRate) =>
    offered.some((preset) => preset.resolution === resolution && preset.frameRate === frameRate),
  );
}

/** The offered preset of exactly `quality`, if any. */
export function presetFor(
  offered: readonly PresetCapability[],
  quality: ShareQuality,
): PresetCapability | undefined {
  return offered.find(
    (preset) => preset.resolution === quality.resolution && preset.frameRate === quality.frameRate,
  );
}

function nearestFrameRate(
  rates: readonly ShareFrameRate[],
  wanted: ShareFrameRate,
): ShareFrameRate {
  // The closest rate; on a tie the lower one, which costs the viewers less.
  return rates.reduce((best, rate) =>
    Math.abs(rate - wanted) < Math.abs(best - wanted) ? rate : best,
  );
}

/**
 * The offered quality nearest to `wanted`: the very one if offered; else the same resolution at
 * the nearest frame rate; else the nearest resolution (a smaller one first on a tie) at its
 * nearest frame rate. `null` when nothing is offered.
 */
export function nearestQuality(
  offered: readonly PresetCapability[],
  wanted: ShareQuality,
): ShareQuality | null {
  const resolutions = offeredResolutions(offered);
  if (resolutions.length === 0) return null;
  const wantedIndex = SHARE_RESOLUTIONS.indexOf(wanted.resolution);
  const resolution = resolutions.reduce((best, candidate) => {
    const distance = Math.abs(SHARE_RESOLUTIONS.indexOf(candidate) - wantedIndex);
    const bestDistance = Math.abs(SHARE_RESOLUTIONS.indexOf(best) - wantedIndex);
    return distance < bestDistance ? candidate : best;
  });
  const frameRate = nearestFrameRate(offeredFrameRates(offered, resolution), wanted.frameRate);
  return { resolution, frameRate, bestFor: wanted.bestFor };
}

/** A new resolution keeps the frame rate and the Best for choice as far as it offers them. */
export function withResolution(
  offered: readonly PresetCapability[],
  quality: ShareQuality,
  resolution: ShareResolution,
): ShareQuality {
  const rates = offeredFrameRates(offered, resolution);
  return rates.length === 0
    ? quality
    : { resolution, frameRate: nearestFrameRate(rates, quality.frameRate), bestFor: quality.bestFor };
}

/**
 * What the modal starts with: the last choice as far as it is still offered, else the default
 * (720p30 in privacy mode, sound on). `quality` is `null` when nothing at all is offered.
 */
export function initialChoice(
  saved: GoLiveChoice | null,
  offered: readonly PresetCapability[],
  privacyMode: boolean,
): {
  surface: ShareSurface;
  deviceId: string | null;
  quality: ShareQuality | null;
  bestFor: BestFor;
  sound: boolean;
} {
  const wanted = saved?.quality ?? (privacyMode ? PRIVACY_DEFAULT_QUALITY : DEFAULT_QUALITY);
  const quality = nearestQuality(offered, wanted);
  return {
    surface: saved?.surface ?? "monitor",
    deviceId: saved?.deviceId ?? null,
    quality,
    bestFor:
      saved?.bestFor ??
      bestForForFrameRate(quality?.frameRate ?? wanted.frameRate, null),
    sound: saved?.sound ?? DEFAULT_SOUND,
  };
}

/**
 * The video device the modal shows chosen: `current` while it is listed, else the call's camera,
 * else the first device listed; `null` when none is.
 */
export function deviceToStream(
  listed: readonly { deviceId: string }[],
  current: string | null,
  callCamera: string | null,
): string | null {
  const has = (id: string | null) => id !== null && listed.some((each) => each.deviceId === id);
  if (has(current)) return current;
  if (has(callCamera)) return callCamera;
  return listed[0]?.deviceId ?? null;
}

// -- The last choice, per device ----------------------------------------------------------------

export const GO_LIVE_STORAGE_KEY = "hub.screenShare.goLive.v1";

/** The subset of `Storage` the choice needs, so a test can hand in a fake. */
export interface ChoiceStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

function isSurface(value: unknown): value is ShareSurface {
  return SHARE_SURFACES.includes(value as ShareSurface);
}

function isResolution(value: unknown): value is ShareResolution {
  return SHARE_RESOLUTIONS.includes(value as ShareResolution);
}

function isFrameRate(value: unknown): value is ShareFrameRate {
  return SHARE_FRAME_RATES.includes(value as ShareFrameRate);
}

function isBestFor(value: unknown): value is BestFor {
  return BEST_FOR_VALUES.includes(value as BestFor);
}

/**
 * The choice kept on this device; `null` when none is kept or what is kept is not a choice. A
 * stored choice without a valid `bestFor` is invalid (no reading of the old shape).
 */
export function readGoLiveChoice(storage: ChoiceStorage | null): GoLiveChoice | null {
  if (storage === null) return null;
  try {
    const raw = storage.getItem(GO_LIVE_STORAGE_KEY);
    if (raw === null) return null;
    const value: unknown = JSON.parse(raw);
    if (typeof value !== "object" || value === null) return null;
    const { surface, deviceId, resolution, frameRate, bestFor, sound } =
      value as Record<string, unknown>;
    if (
      !isSurface(surface) ||
      !isResolution(resolution) ||
      !isFrameRate(frameRate) ||
      !isBestFor(bestFor)
    ) {
      return null;
    }
    return {
      surface,
      deviceId: typeof deviceId === "string" && deviceId !== "" ? deviceId : null,
      quality: { resolution, frameRate, bestFor },
      bestFor,
      sound: typeof sound === "boolean" ? sound : DEFAULT_SOUND,
    };
  } catch {
    return null;
  }
}

/** Keeps the choice on this device; a storage that refuses is no error (it is a comfort). */
export function writeGoLiveChoice(storage: ChoiceStorage | null, choice: GoLiveChoice): void {
  if (storage === null) return;
  try {
    storage.setItem(
      GO_LIVE_STORAGE_KEY,
      JSON.stringify({
        surface: choice.surface,
        deviceId: choice.deviceId,
        resolution: choice.quality.resolution,
        frameRate: choice.quality.frameRate,
        bestFor: choice.bestFor,
        sound: choice.sound,
      }),
    );
  } catch {
    // Private browsing, a full disk: the next open starts from the default.
  }
}
