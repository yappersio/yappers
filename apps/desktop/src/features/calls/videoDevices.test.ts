import { describe, expect, it, vi } from "vitest";

import {
  CAMERA_DEVICE_KEY,
  createCameraChoiceStore,
  createVideoInputStore,
  namesHidden,
  readCameraDevice,
  videoInputName,
  videoInputsOf,
  writeCameraDevice,
} from "./videoDevices";

const device = (kind: MediaDeviceKind, deviceId: string, label = "") => ({ kind, deviceId, label });

/** A webview's `MediaDevices`: the list it answers, and a `devicechange` the test fires. */
function fakeMedia(listed: ReturnType<typeof device>[], allowed = true) {
  let devices = listed;
  const listeners = new Set<() => void>();
  const stopped: string[] = [];
  const media = {
    enumerateDevices: vi.fn(async () => devices as MediaDeviceInfo[]),
    getUserMedia: vi.fn(async () => {
      if (!allowed) throw new DOMException("denied", "NotAllowedError");
      devices = devices.map((each, index) =>
        each.kind === "videoinput" ? { ...each, deviceId: `cam-${index}`, label: `Camera ${index}` } : each,
      );
      return { getTracks: () => [{ stop: () => void stopped.push("track") }] } as unknown as MediaStream;
    }),
    addEventListener: (_type: string, listener: () => void) => void listeners.add(listener),
    removeEventListener: (_type: string, listener: () => void) => void listeners.delete(listener),
  };
  return {
    media: media as unknown as MediaDevices,
    raw: media,
    stopped,
    listeners,
    plug(next: ReturnType<typeof device>[]) {
      devices = next;
      for (const listener of [...listeners]) listener();
    },
  };
}

async function settle() {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

function memoryStorage() {
  const values = new Map<string, string>();
  return {
    values,
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => void values.set(key, value),
    removeItem: (key: string) => void values.delete(key),
  };
}

describe("the video device list", () => {
  it("keeps the cameras that can be chosen, virtual ones included", () => {
    expect(
      videoInputsOf([
        device("audioinput", "mic", "Microphone"),
        device("videoinput", "webcam", "Integrated Webcam"),
        device("videoinput", "obs", "OBS Virtual Camera"),
      ]),
    ).toEqual({
      present: true,
      inputs: [
        { deviceId: "webcam", label: "Integrated Webcam" },
        { deviceId: "obs", label: "OBS Virtual Camera" },
      ],
    });
  });

  it("knows a camera is there before it was allowed, with none to choose yet", () => {
    const listed = videoInputsOf([device("videoinput", "")]);
    expect(listed).toEqual({ present: true, inputs: [] });
    expect(namesHidden(listed)).toBe(true);
    expect(namesHidden(videoInputsOf([device("videoinput", "obs", "OBS Virtual Camera")]))).toBe(false);
    expect(namesHidden(videoInputsOf([]))).toBe(false);
  });

  it("names a device by its place when the webview gives no name", () => {
    const unnamed = (place: number) => `Camera ${place}`;
    expect(videoInputName({ deviceId: "a", label: " " }, 1, unnamed)).toBe("Camera 2");
    expect(videoInputName({ deviceId: "a", label: "OBS Virtual Camera" }, 0, unnamed)).toBe(
      "OBS Virtual Camera",
    );
  });
});

describe("the video device store", () => {
  it("lists while someone listens, follows devices coming and going, then stops", async () => {
    const fake = fakeMedia([device("videoinput", "webcam", "Webcam")]);
    const store = createVideoInputStore(() => fake.media, false);
    expect(store.getSnapshot()).toEqual({ present: null, inputs: null });
    const heard = vi.fn();
    const unsubscribe = store.subscribe(heard);
    await settle();
    expect(store.getSnapshot().inputs).toEqual([{ deviceId: "webcam", label: "Webcam" }]);
    fake.plug([device("videoinput", "webcam", "Webcam"), device("videoinput", "obs", "OBS Virtual Camera")]);
    await settle();
    expect(store.getSnapshot().inputs?.map((each) => each.deviceId)).toEqual(["webcam", "obs"]);
    expect(heard).toHaveBeenCalledTimes(2);
    unsubscribe();
    expect(fake.listeners.size).toBe(0);
  });

  it("asks for the camera once to learn the names, and closes it at once", async () => {
    const fake = fakeMedia([device("videoinput", "")]);
    const store = createVideoInputStore(() => fake.media, false);
    await store.refresh();
    expect(namesHidden(store.getSnapshot())).toBe(true);
    expect(await store.unlockNames()).toBe(true);
    expect(fake.raw.getUserMedia).toHaveBeenCalledWith({ video: true, audio: false });
    expect(fake.stopped).toEqual(["track"]);
    expect(store.getSnapshot().inputs).toEqual([{ deviceId: "cam-0", label: "Camera 0" }]);
  });

  it("keeps the list as it was when the camera is refused", async () => {
    const fake = fakeMedia([device("videoinput", "")], false);
    const store = createVideoInputStore(() => fake.media, false);
    await store.refresh();
    expect(await store.unlockNames()).toBe(false);
    expect(store.getSnapshot()).toEqual({ present: true, inputs: [] });
  });

  it("says a phone has a camera without listing anything", async () => {
    const fake = fakeMedia([]);
    const store = createVideoInputStore(() => fake.media, true);
    store.subscribe(() => {});
    await settle();
    expect(store.getSnapshot()).toEqual({ present: true, inputs: null });
    expect(fake.raw.enumerateDevices).not.toHaveBeenCalled();
  });
});

describe("the chosen camera, per account", () => {
  it("is kept, read back, and forgotten for the default", () => {
    const storage = memoryStorage();
    expect(readCameraDevice(storage)).toBeNull();
    writeCameraDevice(storage, "obs");
    expect(storage.values.get(CAMERA_DEVICE_KEY)).toBe("obs");
    expect(readCameraDevice(storage)).toBe("obs");
    writeCameraDevice(storage, null);
    expect(storage.values.has(CAMERA_DEVICE_KEY)).toBe(false);
  });

  it("starts from what was kept and tells a change", () => {
    const storage = memoryStorage();
    storage.setItem(CAMERA_DEVICE_KEY, "webcam");
    const store = createCameraChoiceStore(storage);
    expect(store.get()).toBe("webcam");
    const heard = vi.fn();
    store.subscribe(heard);
    store.set("obs");
    store.set("obs");
    expect(heard).toHaveBeenCalledOnce();
    expect(readCameraDevice(storage)).toBe("obs");
  });

  it("is no error where storage refuses", () => {
    const refusing = {
      getItem: () => {
        throw new Error("blocked");
      },
      setItem: () => {
        throw new Error("blocked");
      },
      removeItem: () => {
        throw new Error("blocked");
      },
    };
    expect(readCameraDevice(refusing)).toBeNull();
    expect(() => writeCameraDevice(refusing, "obs")).not.toThrow();
  });
});
