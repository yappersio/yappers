import { describe, it, expect, vi, beforeEach } from "vitest";

import { type UIEvent, uiSound, setUITheme, EVENT_MAP, EXPERIENCE_TO_THEME } from "./uiSounds";
import type { UISoundsDeps } from "./uiSounds";
import * as cuelume from "cuelume";

// Mock cuelume
vi.mock("cuelume");

const mockPlay = vi.mocked(cuelume.play);
const mockSetTheme = vi.mocked(cuelume.setTheme);

describe("uiSounds", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  describe("event map", () => {
    it("maps all UI events to valid cues and emphasis levels", () => {
      const validCues = ["tap", "type", "select", "toggle", "open", "close", "navigate",
                         "success", "warning", "error", "loading", "ready", "attention", "count"];
      const validEmphasis = ["subtle", "normal", "strong"];

      Object.entries(EVENT_MAP).forEach(([event, mapping]) => {
        expect(validCues).toContain(mapping.cue);
        expect(validEmphasis).toContain(mapping.emphasis);
      });
    });

    it("includes all documented events from the brief", () => {
      const expectedEvents: UIEvent[] = [
        "callJoin",
        "callLeave",
        "muteToggle",
        "deafenToggle",
        "pttLatch",
        "reactionAdd",
        "reactionRemove",
        "itemCreate",
        "confirmOpen",
        "itemDelete",
        "errorToast",
        "successToast",
        "navigateForward",
        "navigateBack",
        "friendRequestSend",
        "friendRequestAccept",
        "uploadComplete",
        "downloadComplete",
        "menuOpen",
        "menuClose",
      ];

      expectedEvents.forEach((event) => {
        expect(EVENT_MAP).toHaveProperty(event);
      });
    });

    it("plays the correct cue for join/leave events", () => {
      const deps: UISoundsDeps = {
        soundsEnabled: () => true,
        volume: () => 70,
        experience: () => "sky",
        windowHidden: () => false,
        appLocked: () => false,
      };

      uiSound("callJoin", deps);
      expect(mockPlay).toHaveBeenCalledWith("open", expect.objectContaining({ emphasis: "normal" }));

      mockPlay.mockClear();

      uiSound("callLeave", deps);
      expect(mockPlay).toHaveBeenCalledWith("close", expect.objectContaining({ emphasis: "normal" }));
    });

    it("plays subtle toggles for mute/deafen/ptt", () => {
      const deps: UISoundsDeps = {
        soundsEnabled: () => true,
        volume: () => 70,
        experience: () => "sky",
        windowHidden: () => false,
        appLocked: () => false,
      };

      uiSound("muteToggle", deps);
      expect(mockPlay).toHaveBeenCalledWith("toggle", expect.objectContaining({ emphasis: "subtle" }));
    });
  });

  describe("experience to theme mapping", () => {
    it("maps each experience to its correct theme", () => {
      const expectedMapping = {
        sky: "default",
        night: "mech",
        lens: "mech",
        horizon: "default",
        pixel: "bubble",
        relay: "press",
      } as const;

      (Object.entries(expectedMapping) as Array<[keyof typeof expectedMapping, string]>).forEach(
        ([experience, theme]) => {
          expect(EXPERIENCE_TO_THEME[experience]).toBe(theme);
        },
      );
    });

    it("passes the correct theme to cuelume when playing a sound", () => {
      const deps: UISoundsDeps = {
        soundsEnabled: () => true,
        volume: () => 70,
        experience: () => "pixel",
        windowHidden: () => false,
        appLocked: () => false,
      };

      uiSound("itemCreate", deps);
      expect(mockPlay).toHaveBeenCalledWith("success", expect.objectContaining({ theme: "bubble" }));
    });
  });

  describe("settings control", () => {
    it("silences when UI sounds are disabled", () => {
      const deps: UISoundsDeps = {
        soundsEnabled: () => false,
        volume: () => 70,
        experience: () => "sky",
        windowHidden: () => false,
        appLocked: () => false,
      };

      uiSound("callJoin", deps);
      expect(mockPlay).not.toHaveBeenCalled();
    });

    it("silences when volume is zero", () => {
      const deps: UISoundsDeps = {
        soundsEnabled: () => true,
        volume: () => 0,
        experience: () => "sky",
        windowHidden: () => false,
        appLocked: () => false,
      };

      uiSound("callJoin", deps);
      expect(mockPlay).not.toHaveBeenCalled();
    });

    it("passes volume to cuelume", () => {
      const deps: UISoundsDeps = {
        soundsEnabled: () => true,
        volume: () => 50,
        experience: () => "sky",
        windowHidden: () => false,
        appLocked: () => false,
      };

      uiSound("successToast", deps);
      expect(mockPlay).toHaveBeenCalledWith("success", expect.objectContaining({ volume: 50 }));
    });
  });

  describe("window and lock state", () => {
    it("silences when the window is hidden", () => {
      const deps: UISoundsDeps = {
        soundsEnabled: () => true,
        volume: () => 70,
        experience: () => "sky",
        windowHidden: () => true,
        appLocked: () => false,
      };

      uiSound("callJoin", deps);
      expect(mockPlay).not.toHaveBeenCalled();
    });

    it("silences when the app is locked", () => {
      const deps: UISoundsDeps = {
        soundsEnabled: () => true,
        volume: () => 70,
        experience: () => "sky",
        windowHidden: () => false,
        appLocked: () => true,
      };

      uiSound("callJoin", deps);
      expect(mockPlay).not.toHaveBeenCalled();
    });

    it("plays normally when unlocked and window is visible", () => {
      const deps: UISoundsDeps = {
        soundsEnabled: () => true,
        volume: () => 70,
        experience: () => "sky",
        windowHidden: () => false,
        appLocked: () => false,
      };

      uiSound("itemCreate", deps);
      expect(mockPlay).toHaveBeenCalled();
    });
  });

  describe("theme switching", () => {
    it("updates cuelume theme on every look switch", () => {
      setUITheme("night");
      expect(mockSetTheme).toHaveBeenCalledWith("mech");

      mockSetTheme.mockClear();

      setUITheme("pixel");
      expect(mockSetTheme).toHaveBeenCalledWith("bubble");
    });
  });

  describe("edge cases", () => {
    it("handles rapid repeated events", () => {
      const deps: UISoundsDeps = {
        soundsEnabled: () => true,
        volume: () => 70,
        experience: () => "sky",
        windowHidden: () => false,
        appLocked: () => false,
      };

      uiSound("muteToggle", deps);
      uiSound("muteToggle", deps);
      uiSound("muteToggle", deps);

      expect(mockPlay).toHaveBeenCalledTimes(3);
    });

    it("handles rapid look switches", () => {
      const experiences = ["sky", "night", "lens", "horizon", "pixel", "relay"] as const;

      experiences.forEach((exp) => {
        setUITheme(exp);
      });

      expect(mockSetTheme).toHaveBeenCalledTimes(6);
    });

    it("ignores invalid event types gracefully", () => {
      const deps: UISoundsDeps = {
        soundsEnabled: () => true,
        volume: () => 70,
        experience: () => "sky",
        windowHidden: () => false,
        appLocked: () => false,
      };

      // TypeScript would normally prevent this, but testing defensive behavior
      uiSound("invalidEvent" as UIEvent, deps);
      expect(mockPlay).not.toHaveBeenCalled();
    });

    it("respects all silencing conditions simultaneously", () => {
      const deps: UISoundsDeps = {
        soundsEnabled: () => false,
        volume: () => 0,
        experience: () => "sky",
        windowHidden: () => true,
        appLocked: () => true,
      };

      uiSound("callJoin", deps);
      expect(mockPlay).not.toHaveBeenCalled();
    });

    it("plays with various volume levels", () => {
      const volumes = [1, 25, 50, 75, 100];

      volumes.forEach((vol) => {
        mockPlay.mockClear();

        const deps: UISoundsDeps = {
          soundsEnabled: () => true,
          volume: () => vol,
          experience: () => "sky",
          windowHidden: () => false,
          appLocked: () => false,
        };

        uiSound("successToast", deps);
        expect(mockPlay).toHaveBeenCalledWith("success", expect.objectContaining({ volume: vol }));
      });
    });

    it("transitions from locked to unlocked state", () => {
      const deps: UISoundsDeps = {
        soundsEnabled: () => true,
        volume: () => 70,
        experience: () => "sky",
        windowHidden: () => false,
        appLocked: () => true,
      };

      // Locked: no sound
      uiSound("callJoin", deps);
      expect(mockPlay).not.toHaveBeenCalled();

      // Transition to unlocked
      const unlockedDeps: UISoundsDeps = { ...deps, appLocked: () => false };

      mockPlay.mockClear();
      uiSound("callJoin", unlockedDeps);
      expect(mockPlay).toHaveBeenCalled();
    });

    it("transitions from hidden to visible window", () => {
      const deps: UISoundsDeps = {
        soundsEnabled: () => true,
        volume: () => 70,
        experience: () => "sky",
        windowHidden: () => true,
        appLocked: () => false,
      };

      // Hidden: no sound
      uiSound("callJoin", deps);
      expect(mockPlay).not.toHaveBeenCalled();

      // Transition to visible
      const visibleDeps: UISoundsDeps = { ...deps, windowHidden: () => false };

      mockPlay.mockClear();
      uiSound("callJoin", visibleDeps);
      expect(mockPlay).toHaveBeenCalled();
    });
  });

  describe("all mapped events play", () => {
    it("plays a sound for every mapped event when enabled", () => {
      const deps: UISoundsDeps = {
        soundsEnabled: () => true,
        volume: () => 70,
        experience: () => "sky",
        windowHidden: () => false,
        appLocked: () => false,
      };

      const events = Object.keys(EVENT_MAP) as UIEvent[];

      events.forEach((event) => {
        mockPlay.mockClear();
        uiSound(event, deps);
        expect(mockPlay).toHaveBeenCalledTimes(1);
      });
    });
  });
});
