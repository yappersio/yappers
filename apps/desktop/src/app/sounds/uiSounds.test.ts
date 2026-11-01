import { describe, expect, it, vi } from "vitest";

import { EXPERIENCE_IDS, type ExperienceId } from "../../shared/theme/experiences";
import { volumeLevel } from "../notifications/notificationSounds";
import type { CueContext, CueEngine } from "./cuelume/engine";
import { THEMES } from "./cuelume/themes";
import { DEFAULT_UI_SOUND_PREFERENCES, type UISoundPreferences } from "./uiSoundPreferences";
import {
  CUE_GAIN,
  EVENT_MAP,
  EXPERIENCE_TO_THEME,
  FLICKER_MS,
  REPEAT_MS,
  SETTLE_MS,
  createUISounds,
  type UISoundEvent,
} from "./uiSounds";

const EVENTS = Object.keys(EVENT_MAP) as UISoundEvent[];

function setup(overrides: Partial<UISoundPreferences> = {}) {
  const state = {
    preferences: { ...DEFAULT_UI_SOUND_PREFERENCES, ...overrides },
    experience: "sky" as ExperienceId,
    hidden: false,
    locked: false,
    active: true,
    audio: true,
    at: 10_000,
  };
  const context = {} as CueContext;
  const render = vi.fn<CueEngine["render"]>(() => 5);
  const withContext = vi.fn((build: (context: CueContext) => number) => {
    if (!state.audio) return false;
    build(context);
    return true;
  });
  const sounds = createUISounds({
    player: { withContext },
    engine: { render },
    preferences: () => state.preferences,
    experience: () => state.experience,
    windowHidden: () => state.hidden,
    appLocked: () => state.locked,
    userActive: () => state.active,
    now: () => state.at,
  });
  return { state, render, withContext, context, play: sounds.play };
}

describe("the event map", () => {
  it("gives every event a cue every theme carries, and a known emphasis", () => {
    for (const event of EVENTS) {
      const { cue, emphasis } = EVENT_MAP[event];
      for (const theme of Object.values(THEMES)) expect(theme[cue], `${event} ${cue}`).toBeDefined();
      expect(["subtle", "normal", "strong"]).toContain(emphasis);
    }
  });

  it("is the brief's table: each event, its cue, its emphasis and which way it goes", () => {
    const table: [UISoundEvent, string, string, string | undefined][] = [
      ["callJoin", "open", "normal", undefined],
      ["callLeave", "close", "normal", undefined],
      ["toggleOn", "toggle", "subtle", "forward"],
      ["toggleOff", "toggle", "subtle", "back"],
      ["reactionAdd", "select", "subtle", "forward"],
      ["reactionRemove", "select", "subtle", "back"],
      ["created", "success", "normal", undefined],
      ["confirmOpen", "warning", "subtle", undefined],
      ["deleted", "close", "strong", undefined],
      ["errorToast", "error", "normal", undefined],
      ["successToast", "success", "subtle", undefined],
      ["travelForward", "navigate", "subtle", "forward"],
      ["travelBack", "navigate", "subtle", "back"],
      ["friendRequestSent", "success", "subtle", undefined],
      ["friendRequestAccepted", "success", "normal", undefined],
      ["transferDone", "ready", "subtle", undefined],
      ["layerOpen", "open", "subtle", undefined],
      ["layerClose", "close", "subtle", undefined],
      ["click", "tap", "subtle", undefined],
    ];
    expect(table.map(([event]) => event).sort()).toEqual([...EVENTS].sort());
    for (const [event, cue, emphasis, direction] of table) {
      expect(EVENT_MAP[event], event).toMatchObject({ cue, emphasis });
      expect(EVENT_MAP[event].direction, event).toBe(direction);
    }
  });

  it("plays no sound for typing, loading or counts", () => {
    const cues = new Set(EVENTS.map((event) => EVENT_MAP[event].cue));
    for (const cue of ["type", "loading", "count", "attention"]) expect(cues.has(cue as never)).toBe(false);
  });

  it("puts the look in a material: Night and Lens mech, Pixel bubble, Relay press, the rest default", () => {
    expect(EXPERIENCE_TO_THEME).toEqual({
      sky: "default",
      night: "mech",
      lens: "mech",
      horizon: "default",
      pixel: "bubble",
      relay: "press",
      terminal: "mech",
    });
    expect(Object.keys(EXPERIENCE_TO_THEME).sort()).toEqual([...EXPERIENCE_IDS].sort());
  });
});

describe("playing an event", () => {
  it("renders its cue on the shared context at its emphasis, direction and the volume", () => {
    const { state, play, render, context } = setup({ clickSounds: true, volume: 50 });
    for (const event of EVENTS) {
      state.at += 10_000;
      render.mockClear();
      play(event);
      const { cue, emphasis, direction } = EVENT_MAP[event];
      expect(render, event).toHaveBeenCalledTimes(1);
      expect(render).toHaveBeenCalledWith(context, cue, {
        theme: "default",
        emphasis,
        direction,
        volume: volumeLevel(50) * CUE_GAIN,
      });
    }
  });

  it("plays in the material of the look on screen", () => {
    for (const experience of EXPERIENCE_IDS) {
      const { state, play, render } = setup();
      state.experience = experience;
      play("created");
      expect(render.mock.calls[0]?.[2].theme, experience).toBe(EXPERIENCE_TO_THEME[experience]);
    }
  });

  it("follows a look switch from the next cue on", () => {
    const { state, play, render } = setup();
    play("created");
    state.experience = "night";
    state.at += SETTLE_MS;
    play("created");
    state.experience = "pixel";
    state.at += SETTLE_MS;
    play("created");
    expect(render.mock.calls.map((call) => call[2].theme)).toEqual(["default", "mech", "bubble"]);
  });

  it("reads the volume when the cue plays", () => {
    const { state, play, render } = setup({ volume: 100 });
    play("created");
    state.preferences = { ...state.preferences, volume: 20 };
    state.at += SETTLE_MS;
    play("created");
    expect(render.mock.calls.map((call) => call[2].volume)).toEqual([
      CUE_GAIN,
      volumeLevel(20) * CUE_GAIN,
    ]);
  });
});

describe("what silences the cues", () => {
  it("turning interface sounds off silences every event, clicks included", () => {
    const { state, play, render } = setup({ uiSounds: false, clickSounds: true });
    for (const event of EVENTS) {
      state.at += 10_000;
      play(event);
    }
    expect(render).not.toHaveBeenCalled();
  });

  it("silences at volume zero", () => {
    const { play, render } = setup({ volume: 0 });
    play("created");
    expect(render).not.toHaveBeenCalled();
  });

  it("keeps click sounds off by default, and a click needs interface sounds on", () => {
    expect(DEFAULT_UI_SOUND_PREFERENCES.clickSounds).toBe(false);
    const off = setup();
    off.play("click");
    off.state.at += 1_000;
    off.play("created");
    expect(off.render.mock.calls.map((call) => call[1])).toEqual(["success"]);

    const on = setup({ clickSounds: true });
    on.play("click");
    expect(on.render.mock.calls.map((call) => call[1])).toEqual(["tap"]);

    const needs = setup({ clickSounds: true, uiSounds: false });
    needs.play("click");
    expect(needs.render).not.toHaveBeenCalled();
  });

  it("is silent while the app is locked, and plays again once it is not", () => {
    const { state, play, render } = setup();
    state.locked = true;
    play("created");
    expect(render).not.toHaveBeenCalled();
    state.locked = false;
    play("created");
    expect(render).toHaveBeenCalledTimes(1);
  });

  it("is silent while the window is hidden, and plays again once it shows", () => {
    const { state, play, render } = setup();
    state.hidden = true;
    play("created");
    expect(render).not.toHaveBeenCalled();
    state.hidden = false;
    play("created");
    expect(render).toHaveBeenCalledTimes(1);
  });

  it("is silent until the person has touched the page (a browser starts no audio before)", () => {
    const { state, play, render, withContext } = setup();
    state.active = false;
    play("created");
    expect(render).not.toHaveBeenCalled();
    expect(withContext).not.toHaveBeenCalled();
  });

  it("never fails the action it answers: a context that throws is skipped and not remembered", () => {
    const { play, render } = setup();
    render.mockImplementationOnce(() => {
      throw new Error("createConvolver is not supported");
    });
    expect(() => play("created")).not.toThrow();
    play("layerClose");
    expect(render).toHaveBeenCalledTimes(2);
  });

  it("does not remember a cue that made no sound, so the next one is not held back", () => {
    const { state, play, render } = setup();
    state.audio = false;
    play("deleted");
    state.audio = true;
    play("layerClose");
    expect(render.mock.calls.map((call) => call[1])).toEqual(["close"]);
    expect(render.mock.calls[0]?.[2].emphasis).toBe("subtle");
  });
});

describe("several events in one moment", () => {
  const played = (render: ReturnType<typeof setup>["render"]) =>
    render.mock.calls.map((call) => `${call[1]}:${call[2].emphasis}`);

  it("drops a cue less important than the one just played: a dialog closing after its deletion", () => {
    const { state, play, render } = setup();
    play("deleted");
    state.at += 20;
    play("layerClose");
    state.at += 20;
    play("successToast");
    expect(played(render)).toEqual(["close:strong"]);
  });

  it("lets the more important cue through at once, and equals side by side", () => {
    const { state, play, render } = setup();
    play("layerClose");
    state.at += 20;
    play("deleted");
    state.at += 20;
    play("callJoin");
    state.at += 20;
    play("errorToast");
    expect(played(render)).toEqual(["close:subtle", "close:strong", "open:normal", "error:normal"]);
  });

  it("lets an unimportant cue through again once the moment has passed", () => {
    const { state, play, render } = setup();
    play("deleted");
    state.at += SETTLE_MS;
    play("layerClose");
    expect(played(render)).toEqual(["close:strong", "close:subtle"]);
  });

  it("plays two cues of the same importance both: mute on, then off", () => {
    const { state, play, render } = setup();
    play("toggleOn");
    state.at += REPEAT_MS;
    play("toggleOff");
    expect(render.mock.calls.map((call) => call[2].direction)).toEqual(["forward", "back"]);
  });

  it("never restarts the same event within a few ticks of itself: four invites made at once", () => {
    const { state, play, render } = setup();
    for (let invite = 0; invite < 4; invite += 1) {
      play("created");
      state.at += 20;
    }
    expect(render).toHaveBeenCalledTimes(1);
    state.at += REPEAT_MS;
    play("created");
    expect(render).toHaveBeenCalledTimes(2);
  });

  it("hears a layer that closes the moment it opened as opening only, and a real close as both", () => {
    const flicker = setup();
    flicker.play("layerOpen");
    flicker.state.at += FLICKER_MS - 1;
    flicker.play("layerClose");
    flicker.state.at += 1;
    flicker.play("layerOpen");
    expect(played(flicker.render)).toEqual(["open:subtle"]);

    const real = setup();
    real.play("layerOpen");
    real.state.at += FLICKER_MS;
    real.play("layerClose");
    expect(played(real.render)).toEqual(["open:subtle", "close:subtle"]);
  });

  it("warns for a confirmation and says nothing more for the dialog that shows it", () => {
    const { state, play, render } = setup();
    play("confirmOpen");
    state.at += 5;
    play("layerOpen");
    expect(played(render)).toEqual(["warning:subtle"]);
  });
});
