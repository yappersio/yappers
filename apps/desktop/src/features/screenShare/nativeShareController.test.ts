import { describe, expect, it, vi } from "vitest";

import type {
  NativeShareHandle,
  NativeShareRequest,
  ScreenSharePreset,
  ShareQuality,
  SharerHandlers,
} from "../../bridge/screenShareBridge";

import { presetOf, type ScreenShareCapabilities } from "./capabilityProbe";
import {
  createNativeShareController,
  createRoutedShareController,
  type NativeShareDependencies,
} from "./nativeShareController";
import type { ShareController, ShareControllerState, StartRequest } from "./shareController";

/** What the host lists on a Mac: every preset, each with the native H.264 encoder. */
function nativeCapabilities(native = true): ScreenShareCapabilities {
  const sizes = [
    ["p720", 1_280, 720],
    ["p1080", 1_920, 1_080],
    ["p1440", 2_560, 1_440],
    ["source", 2_560, 1_440],
  ] as const;
  const presets = sizes.flatMap(([resolution, maxWidth, maxHeight]) =>
    ([15, 30, 60] as const).map((frameRate) => {
      const preset: ScreenSharePreset = {
        resolution,
        frameRate,
        maxWidth,
        maxHeight,
        targetBps: 2_500_000,
        sharpTextBps: 1_500_000,
        directViewers: 3,
      };
      return {
        ...preset,
        encoder: {
          codec: "h264_annexb" as const,
          codecString: "avc1.640028",
          hardwareAcceleration: "prefer-hardware" as const,
        },
      };
    }),
  );
  return { canCapture: true, native, presets, decoders: ["h264_annexb", "vp8"], h264Level: 51, cameraPreset: null };
}

const Q1080: ShareQuality = { resolution: "p1080", frameRate: 30, bestFor: "motion" };
const Q720_15: ShareQuality = { resolution: "p720", frameRate: 15, bestFor: "motion" };
const GENERATION = "4242";

function request(overrides: Partial<StartRequest> = {}): StartRequest {
  return {
    surface: "window",
    quality: Q1080,
    capabilities: nativeCapabilities(),
    soundAvailable: true,
    sound: true,
    ...overrides,
  };
}

/** A Rust side that answers as told, and what was asked of it. */
function fakeRust() {
  const asked: NativeShareRequest[] = [];
  let handlers: SharerHandlers | null = null;
  const handle = {
    generation: GENERATION,
    changeSource: vi.fn(async () => undefined),
    update: vi.fn(async (_change: { quality: ShareQuality; sound: boolean }) => undefined),
    stop: vi.fn(async () => undefined),
  } satisfies NativeShareHandle;
  let answer: () => Promise<NativeShareHandle> = async () => handle;
  const cancelPick = vi.fn(async () => undefined);
  const pickSource = vi.fn(async (_surface: "monitor" | "window"): Promise<string | null> => "w:42");
  const closePickSource = vi.fn();
  const dependencies: NativeShareDependencies = {
    start: (next, events) => {
      asked.push(next);
      handlers = events;
      return answer();
    },
    cancelPick,
    pickSource: (surface) => pickSource(surface),
    closePickSource,
    errorCode: (error) => (error as { code: string }).code,
  };
  return {
    dependencies,
    cancelPick,
    pickSource,
    closePickSource,
    asked,
    handle,
    answer(next: () => Promise<NativeShareHandle>) {
      answer = next;
    },
    events(): SharerHandlers {
      if (handlers === null) throw new Error("no share started");
      return handlers;
    },
  };
}

const refusal = (code: string) => () => Promise.reject({ code });

async function live() {
  const rust = fakeRust();
  const controller = createNativeShareController(rust.dependencies);
  expect(await controller.start(request())).toEqual({ ok: true });
  return { rust, controller };
}

describe("going live natively", () => {
  it("asks Rust for the chosen kind, quality and sound, and is live with its number", async () => {
    const rust = fakeRust();
    const controller = createNativeShareController(rust.dependencies);
    const phases: string[] = [];
    controller.subscribe(() => phases.push(controller.getState().phase));
    expect(await controller.start(request())).toEqual({ ok: true });
    expect(rust.asked).toEqual([{ surface: "window", quality: Q1080, sound: true }]);
    expect(phases[0]).toBe("picking");
    const state = controller.getState();
    expect(state).toMatchObject({
      phase: "live",
      surface: "window",
      quality: Q1080,
      generation: GENERATION,
      sound: true,
      soundAvailable: true,
    });
    expect(state.preview).toBeNull();
    expect(state.nativePreview).toBe("source");
    expect(state.encoding).toBeNull();
  });

  it("hands the app's own picker's choice to Rust and changes source through that picker", async () => {
    const rust = fakeRust();
    const controller = createNativeShareController(rust.dependencies);
    expect(await controller.start(request({ sourceId: "w:7" }))).toEqual({ ok: true });
    expect(rust.asked).toEqual([{ surface: "window", quality: Q1080, sound: true, source: "w:7" }]);
    expect(controller.getState().nativePreview).toBe("sample");
    const revision = controller.getState().sourceRevision;
    expect(await controller.changeSource()).toEqual({ ok: true });
    expect(controller.getState().sourceRevision).not.toBe(revision);
    expect(rust.pickSource).toHaveBeenCalledExactlyOnceWith("window");
    expect(rust.handle.changeSource).toHaveBeenCalledExactlyOnceWith("w:42");
    await controller.stop();
    expect(controller.getState().nativePreview).toBeNull();
  });

  it("changes nothing when the app's own picker is closed", async () => {
    const rust = fakeRust();
    const controller = createNativeShareController(rust.dependencies);
    await controller.start(request({ sourceId: "w:7" }));
    rust.pickSource.mockResolvedValueOnce(null);
    const revision = controller.getState().sourceRevision;
    expect(await controller.changeSource()).toEqual({ ok: false, reason: "cancelled" });
    expect(controller.getState().sourceRevision).toBe(revision);
    expect(rust.handle.changeSource).not.toHaveBeenCalled();
    expect(controller.getState().phase).toBe("live");
  });

  it("closes an open Change source list when the share ends, and a late pick changes nothing", async () => {
    const rust = fakeRust();
    const controller = createNativeShareController(rust.dependencies);
    await controller.start(request({ sourceId: "w:7" }));
    let pick!: (id: string | null) => void;
    rust.pickSource.mockImplementationOnce(() => new Promise((resolve) => (pick = resolve)));
    const changing = controller.changeSource();
    await Promise.resolve();
    rust.events().onEnded("stopped");
    expect(rust.closePickSource).toHaveBeenCalled();
    pick("w:9");
    expect(await changing).toEqual({ ok: false, reason: "cancelled" });
    expect(rust.handle.changeSource).not.toHaveBeenCalled();
  });

  it("shows the system's picker again where the share started without its own", async () => {
    const { rust, controller } = await live();
    expect(await controller.changeSource()).toEqual({ ok: true });
    expect(rust.pickSource).not.toHaveBeenCalled();
    expect(rust.handle.changeSource).toHaveBeenCalledExactlyOnceWith(undefined);
  });

  it("changes Best for through the native update, without a restart", async () => {
    const { rust, controller } = await live();
    expect(controller.getState().bestFor).toBe("motion");
    expect(await controller.setBestFor("text")).toEqual({ ok: true });
    expect(rust.handle.update).toHaveBeenCalledExactlyOnceWith({
      quality: { ...Q1080, bestFor: "text" },
      sound: true,
    });
    expect(controller.getState()).toMatchObject({
      phase: "live",
      quality: { ...Q1080, bestFor: "text" },
      bestFor: "text",
    });
    expect(rust.asked).toHaveLength(1);
  });

  it("asks for no sound where the host cannot capture it", async () => {    const rust = fakeRust();
    const controller = createNativeShareController(rust.dependencies);
    await controller.start(request({ soundAvailable: false, sound: true }));
    expect(rust.asked[0]?.sound).toBe(false);
    expect(controller.getState().soundAvailable).toBe(false);
  });

  it("does not start without a native capture or a preset it encodes", async () => {
    const rust = fakeRust();
    const controller = createNativeShareController(rust.dependencies);
    expect(await controller.start(request({ capabilities: nativeCapabilities(false) }))).toEqual({
      ok: false,
      reason: "unsupported",
    });
    const capabilities = nativeCapabilities();
    const preset = presetOf(capabilities, "p1080", 30);
    if (preset !== undefined) preset.encoder = null;
    expect(await controller.start(request({ capabilities }))).toEqual({
      ok: false,
      reason: "unsupported",
    });
    expect(rust.asked).toEqual([]);
  });

  it("takes a closed picker for nothing, and tells a refused capture apart", async () => {
    const cases = [
      ["screen_share_capture_cancelled", { reason: "cancelled" }],
      ["screen_share_capture_denied", { reason: "capture_denied" }],
      ["screen_share_capture_failed", { reason: "capture_failed", name: "NativeCapture" }],
      ["screen_share_not_in_call", { reason: "backend", code: "screen_share_not_in_call" }],
    ] as const;
    for (const [code, failure] of cases) {
      const rust = fakeRust();
      rust.answer(refusal(code));
      const controller = createNativeShareController(rust.dependencies);
      expect(await controller.start(request())).toEqual({ ok: false, ...failure });
      expect(controller.getState()).toMatchObject({ phase: "idle", ended: null });
    }
  });

  it("answers busy to a second start while the picker is open", async () => {
    const rust = fakeRust();
    let pick!: (handle: NativeShareHandle) => void;
    rust.answer(() => new Promise((resolve) => (pick = resolve)));
    const controller = createNativeShareController(rust.dependencies);
    const first = controller.start(request());
    expect(await controller.start(request())).toEqual({ ok: false, reason: "busy" });
    pick(rust.handle);
    expect(await first).toEqual({ ok: true });
    expect(rust.asked).toHaveLength(1);
  });

  it("stops a share that a stop asked for while the picker was open", async () => {
    const rust = fakeRust();
    let pick!: (handle: NativeShareHandle) => void;
    rust.answer(() => new Promise((resolve) => (pick = resolve)));
    const controller = createNativeShareController(rust.dependencies);
    const starting = controller.start(request());
    await controller.stop();
    pick(rust.handle);
    expect(await starting).toEqual({ ok: false, reason: "cancelled" });
    expect(rust.handle.stop).toHaveBeenCalledOnce();
    expect(controller.getState()).toMatchObject({ phase: "idle", ended: null });
  });

  it("closes an open picker on stop, and a later start is not busy (R03)", async () => {
    const rust = fakeRust();
    let close!: () => void;
    rust.answer(
      () =>
        new Promise((_resolve, reject) => {
          close = () => reject({ code: "screen_share_capture_cancelled" });
        }),
    );
    rust.cancelPick.mockImplementation(async () => {
      close();
      return undefined;
    });
    const controller = createNativeShareController(rust.dependencies);
    const starting = controller.start(request());
    await controller.stop();
    expect(rust.cancelPick).toHaveBeenCalledOnce();
    expect(await starting).toEqual({ ok: false, reason: "cancelled" });
    expect(controller.getState().phase).toBe("idle");
    rust.answer(async () => rust.handle);
    expect(await controller.start(request())).toEqual({ ok: true });
  });
});

describe("a live native share", () => {
  it("changes the source in Rust; a closed picker or a refusal changes nothing", async () => {
    const { rust, controller } = await live();
    expect(await controller.changeSource()).toEqual({ ok: true });
    rust.handle.changeSource.mockRejectedValueOnce({ code: "screen_share_capture_cancelled" });
    expect(await controller.changeSource()).toEqual({ ok: false, reason: "cancelled" });
    rust.handle.changeSource.mockRejectedValueOnce({ code: "screen_share_capture_denied" });
    expect(await controller.changeSource()).toEqual({ ok: false, reason: "capture_denied" });
    expect(rust.handle.changeSource).toHaveBeenCalledTimes(3);
    expect(controller.getState()).toMatchObject({ phase: "live", changing: false });
  });

  it("treats a rejected change after stop as cancelled", async () => {
    const { rust, controller } = await live();
    let reject!: () => void;
    rust.handle.changeSource.mockImplementationOnce(() => new Promise<undefined>((_, fail) => {
      reject = () => fail({ code: "screen_share_not_live" });
    }));
    const changing = controller.changeSource();
    await Promise.resolve();
    rust.events().onEnded("stopped");
    reject();
    expect(await changing).toEqual({ ok: false, reason: "cancelled" });
  });

  it("does one change at a time", async () => {
    const { rust, controller } = await live();
    let done!: () => void;
    rust.handle.changeSource.mockImplementationOnce(
      () => new Promise<undefined>((resolve) => (done = () => resolve(undefined))),
    );
    const changing = controller.changeSource();
    expect(controller.getState().changing).toBe(true);
    expect(await controller.setQuality(Q720_15)).toEqual({ ok: false, reason: "busy" });
    expect(await controller.setSound(false)).toEqual({ ok: false, reason: "busy" });
    done();
    expect(await changing).toEqual({ ok: true });
    expect(rust.handle.update).not.toHaveBeenCalled();
  });

  it("starts the capture over at a new quality, with the sound as it is", async () => {
    const { rust, controller } = await live();
    expect(await controller.setQuality(Q1080)).toEqual({ ok: true });
    expect(rust.handle.update).not.toHaveBeenCalled();
    expect(await controller.setQuality(Q720_15)).toEqual({ ok: true });
    expect(rust.handle.update).toHaveBeenLastCalledWith({ quality: Q720_15, sound: true });
    expect(controller.getState().quality).toEqual(Q720_15);

    rust.handle.update.mockRejectedValueOnce({ code: "screen_share_capture_failed" });
    expect(await controller.setQuality(Q1080)).toMatchObject({ ok: false });
    expect(controller.getState().quality).toEqual(Q720_15);
  });

  it("turns the sound off and on, and back on a refusal", async () => {
    const { rust, controller } = await live();
    expect(await controller.setSound(true)).toEqual({ ok: true });
    expect(rust.handle.update).not.toHaveBeenCalled();
    expect(await controller.setSound(false)).toEqual({ ok: true });
    expect(rust.handle.update).toHaveBeenLastCalledWith({ quality: Q1080, sound: false });
    expect(controller.getState().sound).toBe(false);

    rust.handle.update.mockRejectedValueOnce({ code: "screen_share_capture_failed" });
    expect(await controller.setSound(true)).toMatchObject({ ok: false });
    expect(controller.getState().sound).toBe(false);
  });

  it("has no sound to turn on where the host cannot capture it", async () => {
    const rust = fakeRust();
    const controller = createNativeShareController(rust.dependencies);
    await controller.start(request({ soundAvailable: false }));
    expect(await controller.setSound(true)).toEqual({ ok: false, reason: "unsupported" });
  });

  it("shows the viewers and the quality notices", async () => {
    const { rust, controller } = await live();
    const viewer = { accountId: "a".repeat(64), deviceId: "b".repeat(64) };
    rust.events().onViewers([viewer]);
    rust.events().onNotice("path_pressure");
    rust.events().onTargets({ encoding: 0, bitrateBps: 1_000_000, fps: 15, resolution: "p720" });
    rust.events().onKeyframeWanted(0);
    expect(controller.getState()).toMatchObject({
      viewers: [viewer],
      notice: { kind: "path_pressure", seq: 1 },
      quality: Q1080,
    });
  });

  it("stops in Rust when the person stops it, and that is no news", async () => {
    const { rust, controller } = await live();
    await controller.stop();
    expect(rust.handle.stop).toHaveBeenCalledOnce();
    expect(controller.getState()).toMatchObject({ phase: "idle", ended: null });
  });
});

describe("a native share's blocked sound (R04)", () => {
  it("is a numbered notice while the share runs, and nothing after it", async () => {
    const { rust, controller } = await live();
    rust.events().onSoundBlocked?.();
    expect(controller.getState().notice).toEqual({ kind: "sound_blocked", seq: 1 });
    rust.events().onSoundBlocked?.();
    expect(controller.getState().notice).toEqual({ kind: "sound_blocked", seq: 2 });
    await controller.stop();
    rust.events().onSoundBlocked?.();
    expect(controller.getState().notice).toBeNull();
  });
});

describe("a native capture that stops on its own", () => {
  it.each([
    ["source_closed", { reason: "source_closed" }],
    ["failed", { reason: "capture_failed" }],
    ["stopped", null],
  ] as const)("ends the share when it %s, and stops it in Rust", async (reason, ended) => {
    const { rust, controller } = await live();
    rust.events().onCaptureEnded?.(reason);
    await Promise.resolve();
    expect(rust.handle.stop).toHaveBeenCalledOnce();
    // The share's own end that follows changes nothing more.
    rust.events().onEnded("stopped");
    await Promise.resolve();
    expect(controller.getState()).toMatchObject({ phase: "idle", ended });
  });

  it("ends with the backend's reason, which stops the capture in Rust itself", async () => {
    const { rust, controller } = await live();
    rust.events().onEnded("app_locked");
    expect(rust.handle.stop).not.toHaveBeenCalled();
    expect(controller.getState()).toMatchObject({
      phase: "idle",
      ended: { reason: "app_locked" },
    });
    controller.dismissEnded();
    expect(controller.getState().ended).toBeNull();
  });
});

describe("the routed controller", () => {
  /** A controller that records what it is asked and shows `phase`. */
  function stub(phase: ShareControllerState["phase"] = "idle") {
    let state = { phase } as ShareControllerState;
    const listeners = new Set<() => void>();
    const controller = {
      getState: () => state,
      subscribe: (listener: () => void) => {
        listeners.add(listener);
        return () => void listeners.delete(listener);
      },
      start: vi.fn(async () => ({ ok: true as const })),
      changeSource: vi.fn(async () => ({ ok: true as const })),
      setQuality: vi.fn(async () => ({ ok: true as const })),
      setBestFor: vi.fn(async () => ({ ok: true as const })),
      setSound: vi.fn(async () => ({ ok: true as const })),
      stop: vi.fn(async () => undefined),
      dismissEnded: vi.fn(),
    } satisfies ShareController;
    return {
      controller,
      set(next: ShareControllerState["phase"]) {
        state = { phase: next } as ShareControllerState;
        for (const listener of [...listeners]) listener();
      },
    };
  }

  it("starts where the capabilities say, and sends the rest to the one that started", async () => {
    const webview = stub();
    const native = stub();
    const routed = createRoutedShareController(webview.controller, native.controller);
    await routed.start(request());
    expect(native.controller.start).toHaveBeenCalledOnce();
    native.set("live");
    expect(routed.getState().phase).toBe("live");
    await routed.changeSource();
    await routed.setQuality(Q720_15);
    await routed.setSound(false);
    await routed.stop();
    routed.dismissEnded();
    expect(native.controller.changeSource).toHaveBeenCalledOnce();
    expect(native.controller.setQuality).toHaveBeenCalledOnce();
    expect(native.controller.setSound).toHaveBeenCalledOnce();
    expect(native.controller.stop).toHaveBeenCalledOnce();
    expect(native.controller.dismissEnded).toHaveBeenCalledOnce();
    expect(webview.controller.changeSource).not.toHaveBeenCalled();
  });

  it("answers busy to the other kind while one shares, and tells every change", async () => {
    const webview = stub();
    const native = stub();
    const routed = createRoutedShareController(webview.controller, native.controller);
    const heard = vi.fn();
    routed.subscribe(heard);
    await routed.start(request());
    native.set("live");
    expect(
      await routed.start(request({ capabilities: nativeCapabilities(false) })),
    ).toEqual({ ok: false, reason: "busy" });
    expect(webview.controller.start).not.toHaveBeenCalled();
    native.set("idle");
    await routed.start(request({ capabilities: nativeCapabilities(false) }));
    expect(webview.controller.start).toHaveBeenCalledOnce();
    expect(heard).toHaveBeenCalled();
  });

  it("reports a refused listed source without another picker", async () => {
    const webview = stub();
    const native = stub();
    native.controller.start.mockResolvedValueOnce({
      ok: false,
      reason: "capture_failed",
      name: "NativeCapture",
    } as never);
    const routed = createRoutedShareController(webview.controller, native.controller);
    expect(await routed.start(request({ sourceId: "w:7" }))).toMatchObject({
      ok: false, reason: "capture_failed",
    });
    expect(webview.controller.start).not.toHaveBeenCalled();
  });

  it("uses the page picker when native capture is unavailable", async () => {
    const webview = stub();
    const native = stub();
    native.controller.start.mockResolvedValueOnce({
      ok: false, reason: "backend", code: "screen_share_capture_unavailable",
    } as never);
    const routed = createRoutedShareController(webview.controller, native.controller);
    expect(await routed.start(request({ sourceId: "w:7" }))).toEqual({ ok: true });
    expect(webview.controller.start).toHaveBeenCalledOnce();
    const asked = webview.controller.start.mock.calls[0] as unknown as [StartRequest];
    expect(asked[0].sourceId).toBeUndefined();
    expect(asked[0].capabilities.native).toBe(false);
    webview.set("live");
    await routed.stop();
    expect(webview.controller.stop).toHaveBeenCalledOnce();
  });

  it("keeps a cancelled native pick cancelled, without the page's picker", async () => {
    const webview = stub();
    const native = stub();
    native.controller.start.mockResolvedValueOnce({ ok: false, reason: "cancelled" } as never);
    const routed = createRoutedShareController(webview.controller, native.controller);
    expect(await routed.start(request({ sourceId: "w:7" }))).toEqual({ ok: false, reason: "cancelled" });
    expect(webview.controller.start).not.toHaveBeenCalled();
  });

  it("sends a video device to the page's own capture on a Mac", async () => {
    const webview = stub();
    const native = stub();
    const routed = createRoutedShareController(webview.controller, native.controller);
    await routed.start(request({ surface: "device", deviceId: "obs" }));
    expect(webview.controller.start).toHaveBeenCalledOnce();
    expect(native.controller.start).not.toHaveBeenCalled();
    webview.set("live");
    await routed.stop();
    expect(webview.controller.stop).toHaveBeenCalledOnce();
  });
});
