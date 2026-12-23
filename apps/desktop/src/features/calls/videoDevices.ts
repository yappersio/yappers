// The video devices of this computer (decision 2026-11-20, "OBS as a source"): the cameras the webview
// lists (`enumerateDevices`, `videoinput`), virtual ones such as OBS Virtual Camera included, and
// the camera this account chose for its calls.
//
//   - Devices are listed without asking for permission. Before the camera was allowed, the webview
//     lists a camera without its id or name: there is a camera, but none to choose yet.
//     `unlockNames` asks once (the camera opens for a moment and is closed at once), then lists
//     again with the names.
//   - The list follows devices coming and going while someone listens.
//   - A phone always has a camera (its webview may list none until allowed) and chooses none: it
//     flips between the front and the back one.
//   - The chosen camera is kept per account; `null` is "Default". A chosen camera that is gone
//     stays chosen (it may come back); the camera then opens the default one and says so
//     (`cameraCapture.ts`).

import { useSyncExternalStore } from "react";

import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { accountStorage } from "../../shared/storage/scopedStorage";

/** One video device that can be chosen: its id, and its name (empty until the camera is allowed). */
export interface VideoInput {
  deviceId: string;
  label: string;
}

export interface VideoInputsSnapshot {
  /** Whether any camera is plugged in; `null` until known. */
  present: boolean | null;
  /** The cameras that can be chosen; `null` until listed, and always on a phone. */
  inputs: VideoInput[] | null;
}

/** The webview's devices as the list a picker shows. */
export function videoInputsOf(
  devices: readonly Pick<MediaDeviceInfo, "kind" | "deviceId" | "label">[],
): { present: boolean; inputs: VideoInput[] } {
  const cameras = devices.filter((device) => device.kind === "videoinput");
  return {
    present: cameras.length > 0,
    inputs: cameras
      .filter((device) => device.deviceId !== "")
      .map((device) => ({ deviceId: device.deviceId, label: device.label })),
  };
}

/** Whether a camera is there but the webview hides which: names come after permission. */
export function namesHidden(snapshot: VideoInputsSnapshot): boolean {
  return (
    snapshot.present === true &&
    snapshot.inputs !== null &&
    (snapshot.inputs.length === 0 || snapshot.inputs.every((input) => input.label === ""))
  );
}

/** A device's name in a list: its own, or "Camera 2" by its place when the webview gives none. */
export function videoInputName(
  input: VideoInput,
  index: number,
  unnamed: (place: number) => string,
): string {
  const label = input.label.trim();
  return label.length > 0 ? label : unnamed(index + 1);
}

export interface VideoInputStore {
  subscribe(listener: () => void): () => void;
  getSnapshot(): VideoInputsSnapshot;
  /** Lists the devices again. */
  refresh(): Promise<void>;
  /** Asks for the camera once so the webview names its devices; whether it was allowed. */
  unlockNames(): Promise<boolean>;
}

export function createVideoInputStore(
  media: () => MediaDevices | undefined,
  mobile: boolean,
): VideoInputStore {
  let snapshot: VideoInputsSnapshot = mobile
    ? { present: true, inputs: null }
    : { present: null, inputs: null };
  const listeners = new Set<() => void>();
  const publish = (next: VideoInputsSnapshot) => {
    snapshot = next;
    for (const listener of [...listeners]) listener();
  };
  const refresh = async (): Promise<void> => {
    if (mobile) return;
    const devices = await media()?.enumerateDevices().catch(() => []) ?? [];
    const next = videoInputsOf(devices);
    if (sameSnapshot(snapshot, next)) return;
    publish(next);
  };
  const onChange = () => void refresh();
  return {
    subscribe(listener) {
      if (listeners.size === 0 && !mobile) {
        void refresh();
        media()?.addEventListener("devicechange", onChange);
      }
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) media()?.removeEventListener("devicechange", onChange);
      };
    },
    getSnapshot: () => snapshot,
    refresh,
    async unlockNames() {
      const devices = media();
      if (devices === undefined) return false;
      try {
        const stream = await devices.getUserMedia({ video: true, audio: false });
        for (const track of stream.getTracks()) track.stop();
      } catch {
        return false;
      }
      await refresh();
      return true;
    },
  };
}

function sameSnapshot(
  current: VideoInputsSnapshot,
  next: { present: boolean; inputs: VideoInput[] },
): boolean {
  return (
    current.present === next.present &&
    current.inputs !== null &&
    current.inputs.length === next.inputs.length &&
    current.inputs.every(
      (input, index) =>
        input.deviceId === next.inputs[index]?.deviceId && input.label === next.inputs[index]?.label,
    )
  );
}

/** This computer's video devices. */
export const videoInputStore: VideoInputStore = createVideoInputStore(
  () => globalThis.navigator?.mediaDevices,
  isMobileRuntime(),
);

/** The video devices, followed while mounted. */
export function useVideoInputs(): VideoInputsSnapshot {
  return useSyncExternalStore(
    videoInputStore.subscribe,
    videoInputStore.getSnapshot,
    videoInputStore.getSnapshot,
  );
}

// -- The chosen camera, per account ------------------------------------------------------------

export const CAMERA_DEVICE_KEY = "hub.calls.cameraDevice.v1";

type ChoiceStorage = Pick<Storage, "getItem" | "setItem" | "removeItem">;

/** The camera this account chose; `null` is the default one. */
export function readCameraDevice(storage: Pick<Storage, "getItem"> | null): string | null {
  try {
    const value = storage?.getItem(CAMERA_DEVICE_KEY) ?? null;
    return value === null || value === "" ? null : value;
  } catch {
    return null;
  }
}

/** Keeps the chosen camera; `null` goes back to the default one. */
export function writeCameraDevice(storage: ChoiceStorage | null, deviceId: string | null): void {
  try {
    if (deviceId === null) storage?.removeItem(CAMERA_DEVICE_KEY);
    else storage?.setItem(CAMERA_DEVICE_KEY, deviceId);
  } catch {
    // Blocked storage: the choice holds for this visit.
  }
}

export interface CameraChoiceStore {
  get(): string | null;
  set(deviceId: string | null): void;
  subscribe(listener: () => void): () => void;
}

export function createCameraChoiceStore(storage: ChoiceStorage | null): CameraChoiceStore {
  let chosen = readCameraDevice(storage);
  const listeners = new Set<() => void>();
  return {
    get: () => chosen,
    set(deviceId) {
      if (deviceId === chosen) return;
      chosen = deviceId;
      writeCameraDevice(storage, deviceId);
      for (const listener of [...listeners]) listener();
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
  };
}

/** The camera this account chose for its calls. */
export const cameraChoiceStore: CameraChoiceStore = createCameraChoiceStore(accountStorage);

/** The chosen camera, followed while mounted. */
export function useCameraChoice(): string | null {
  return useSyncExternalStore(
    cameraChoiceStore.subscribe,
    cameraChoiceStore.get,
    cameraChoiceStore.get,
  );
}
