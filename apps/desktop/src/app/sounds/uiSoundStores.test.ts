// `uiSound` on the real stores: the preferences, the look, the app lock and the window. Only the
// audio itself is replaced (the shared player's context loan, and the engine's rendering).

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { appLockStore } from "../../features/lock/appLockStore";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { notificationPreferencesStore } from "../notifications/notificationPreferences";
import { DEFAULT_UI_SOUND_PREFERENCES, uiSoundPreferencesStore } from "./uiSoundPreferences";
import { CUE_GAIN, SETTLE_MS, uiSound } from "./uiSounds";

const audio = vi.hoisted(() => ({
  render: vi.fn<(context: unknown, cue: string, options: { theme: string; volume: number }) => number>(() => 4),
}));

vi.mock("./cuelume/engine", () => ({ createCueEngine: () => ({ render: audio.render }) }));
vi.mock("../notifications/notificationSounds", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../notifications/notificationSounds")>();
  return {
    ...actual,
    soundPlayer: {
      ...actual.soundPlayer,
      withContext: (build: (context: never) => number) => {
        build({} as never);
        return true;
      },
    },
  };
});

let clock = 0;

/** The next play is a moment later than the last, so no event is held back by the previous one. */
function later() {
  clock += 10 * SETTLE_MS;
}

function unlock(seq: number) {
  appLockStore.getState().apply({ passwordSet: false, locked: false, keysSealed: false, retryAtMs: null, seq });
}

beforeEach(() => {
  // The singleton keeps what it last played, so the clock only moves forward across the tests.
  later();
  vi.spyOn(performance, "now").mockImplementation(() => clock);
  audio.render.mockClear();
  unlock(1);
  uiSoundPreferencesStore.getState().update({ ...DEFAULT_UI_SOUND_PREFERENCES });
  notificationPreferencesStore.getState().update({ doNotDisturb: false });
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("uiSound on the app's stores", () => {
  it("plays an event's cue once the app is open", () => {
    uiSound("created");
    expect(audio.render).toHaveBeenCalledTimes(1);
    expect(audio.render.mock.calls[0]?.[1]).toBe("success");
  });

  it("is silent while the app is locked or its keys are sealed, and plays again once it opens", () => {
    appLockStore.getState().apply({ passwordSet: true, locked: true, keysSealed: false, retryAtMs: null, seq: 2 });
    uiSound("created");
    later();
    appLockStore.getState().apply({ passwordSet: true, locked: true, keysSealed: true, retryAtMs: null, seq: 3 });
    uiSound("created");
    expect(audio.render).not.toHaveBeenCalled();
    later();
    appLockStore.getState().apply({ passwordSet: true, locked: false, keysSealed: false, retryAtMs: null, seq: 4 });
    uiSound("created");
    expect(audio.render).toHaveBeenCalledTimes(1);
  });

  it("is silent while the window is hidden", () => {
    vi.stubGlobal("document", { visibilityState: "hidden" });
    uiSound("created");
    expect(audio.render).not.toHaveBeenCalled();
    vi.stubGlobal("document", { visibilityState: "visible" });
    later();
    uiSound("created");
    expect(audio.render).toHaveBeenCalledTimes(1);
  });

  it("stays on under Do Not Disturb: it answers the person's own actions", () => {
    notificationPreferencesStore.getState().update({ doNotDisturb: true });
    uiSound("created");
    expect(audio.render).toHaveBeenCalledTimes(1);
  });

  it("follows the interface sound settings: off is silent, click sounds are off by default", () => {
    uiSound("click");
    expect(audio.render).not.toHaveBeenCalled();
    later();
    uiSoundPreferencesStore.getState().update({ clickSounds: true });
    uiSound("click");
    expect(audio.render.mock.calls.map((call) => call[1])).toEqual(["tap"]);
    later();
    uiSoundPreferencesStore.getState().update({ uiSounds: false });
    uiSound("created");
    uiSound("click");
    expect(audio.render).toHaveBeenCalledTimes(1);
  });

  it("plays in the material of the look on screen, and follows a look switch", () => {
    const before = appliedAppearanceStore.getState().effective;
    try {
      appliedAppearanceStore.setState({ effective: { ...before, experience: "night" } });
      uiSound("created");
      later();
      appliedAppearanceStore.setState({ effective: { ...before, experience: "pixel" } });
      uiSound("created");
      later();
      appliedAppearanceStore.setState({ effective: { ...before, experience: "sky" } });
      uiSound("created");
      expect(audio.render.mock.calls.map((call) => call[2].theme)).toEqual([
        "mech",
        "bubble",
        "default",
      ]);
    } finally {
      appliedAppearanceStore.setState({ effective: before });
    }
  });

  it("scales the cue by the interface volume, not by the notification volume", () => {
    notificationPreferencesStore.getState().update({ volume: 10 });
    uiSoundPreferencesStore.getState().update({ volume: 100 });
    uiSound("created");
    expect(audio.render.mock.calls[0]?.[2].volume).toBe(CUE_GAIN);
    notificationPreferencesStore.getState().update({ volume: 70 });
  });
});
