import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import type { MessageCatalog } from "../../i18n/types";

import {
  requestCallPermissions,
  type CallPermissionDeps,
  type CallPermissionStep,
  type CallPermissionOutcome,
  type SystemMediaAccess,
} from "./callPermissions";

function stream(stopped: string[] = [], name = "track"): MediaStream {
  return {
    getTracks: () => [{ stop: () => stopped.push(name) }],
  } as unknown as MediaStream;
}

function denied(name: string): Error {
  return Object.assign(new Error("Permission denied"), { name });
}

function fixture(
  answer: (constraints: MediaStreamConstraints) => Promise<MediaStream>,
  settingsAvailable = true,
  system: (step: CallPermissionStep) => Promise<SystemMediaAccess> = async () => "unknown",
) {
  const stopped: string[] = [];
  const notices: { title: string; action?: { label: string; onAction(): void } }[] = [];
  const settingsOpened: string[] = [];
  const order: string[] = [];
  const deps: CallPermissionDeps = {
    systemAccess: async (step) => {
      order.push(`system:${step}`);
      return system(step);
    },
    getUserMedia: (constraints) => {
      order.push(constraints.audio === true ? "webview:microphone" : "webview:camera");
      return answer(constraints);
    },
    notify: (notice) => notices.push(notice),
    openSettings: (step) => { settingsOpened.push(step); },
    canOpenSettings: () => settingsAvailable,
    text: () => enCatalog as MessageCatalog,
  };
  const steps: (CallPermissionStep | null)[] = [];
  const run = (video: boolean): Promise<CallPermissionOutcome> =>
    requestCallPermissions({
      video,
      onStep: (step) => steps.push(step),
      current: () => true,
    }, deps);
  return { run, steps, stopped, notices, order, settingsOpened: () => settingsOpened };
}

describe("requestCallPermissions", () => {
  // Mac QA 2026-12-04: the system's grant is settled before the webview opens the device.
  it("asks the system's grant before each webview probe", async () => {
    const f = fixture(async (constraints) => stream(f.stopped,
      constraints.audio === true ? "microphone" : "camera"), true, async () => "granted");

    const outcome = await f.run(true);

    expect(outcome).toEqual({ microphone: true, camera: true });
    expect(f.order).toEqual([
      "system:microphone", "webview:microphone", "system:camera", "webview:camera",
    ]);
  });

  it("stops at a microphone the system refused without opening it in the webview", async () => {
    const f = fixture(async () => stream(f.stopped, "microphone"), true,
      async (step) => step === "microphone" ? "denied" : "granted");

    const outcome = await f.run(true);

    expect(outcome).toEqual({ microphone: false, camera: false });
    expect(f.order).toEqual(["system:microphone"]);
    expect(f.notices[0]!.title).toBe(enCatalog.calls.microphoneDenied);
  });

  it("asks the microphone, then the camera of a video call, and stops both probes", async () => {
    const f = fixture(async (constraints) => stream(f.stopped,
      constraints.audio === true ? "microphone" : "camera"));

    const outcome = await f.run(true);

    expect(outcome).toEqual({ microphone: true, camera: true });
    expect(f.steps).toEqual(["microphone", "camera", null]);
    expect(f.stopped).toEqual(["microphone", "camera"]);
    expect(f.notices).toEqual([]);
  });

  it("asks only the microphone of a voice call", async () => {
    const f = fixture(async () => stream(f.stopped, "microphone"));

    const outcome = await f.run(false);

    expect(outcome).toEqual({ microphone: true, camera: false });
    expect(f.steps).toEqual(["microphone", null]);
    expect(f.stopped).toEqual(["microphone"]);
  });

  it("stops at a refused microphone, asks no camera, and offers Open settings", async () => {
    const f = fixture(async () => { throw denied("NotAllowedError"); });

    const outcome = await f.run(true);

    expect(outcome).toEqual({ microphone: false, camera: false });
    expect(f.steps).toEqual(["microphone", null]);
    expect(f.notices).toHaveLength(1);
    expect(f.notices[0]!.title).toBe(enCatalog.calls.microphoneDenied);
    expect(f.notices[0]!.action?.label).toBe(enCatalog.voice.openSettings);
    f.notices[0]!.action?.onAction();
    expect(f.settingsOpened()).toEqual(["microphone"]);
  });

  it("hides Open settings where the platform has no page", async () => {
    const f = fixture(async () => { throw denied("NotAllowedError"); }, false);

    await f.run(false);

    expect(f.notices[0]!.title).toBe(enCatalog.calls.microphoneDenied);
    expect(f.notices[0]!.action).toBeUndefined();
  });

  it("keeps the microphone and says the call is voice only when the camera is refused", async () => {
    let calls = 0;
    const f = fixture(async () => {
      calls += 1;
      if (calls === 2) throw denied("NotAllowedError");
      return stream(f.stopped, "microphone");
    });

    const outcome = await f.run(true);

    expect(outcome).toEqual({ microphone: true, camera: false });
    expect(f.steps).toEqual(["microphone", "camera", null]);
    expect(f.notices[0]!.title).toBe(enCatalog.calls.cameraDeniedVoiceOnly);
    f.notices[0]!.action?.onAction();
    expect(f.settingsOpened()).toEqual(["camera"]);
  });

  it("does not call a missing media API a refusal", async () => {
    const f = fixture(async () => { throw new Error("media_devices_unavailable"); });

    const outcome = await f.run(false);

    expect(outcome).toEqual({ microphone: true, camera: false });
    expect(f.notices).toEqual([]);
  });
});
