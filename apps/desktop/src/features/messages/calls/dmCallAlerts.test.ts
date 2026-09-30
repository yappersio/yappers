import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  DEFAULT_NOTIFICATION_PREFERENCES,
  type NotificationPreferences,
} from "../../../app/notifications/notificationPreferences";
import type { SoundPlayer } from "../../../app/notifications/notificationSounds";
import type { SoundKind } from "../../../app/notifications/soundPalettes";
import { enCatalog } from "../../../i18n/catalogs/en";
import { trCatalog } from "../../../i18n/catalogs/tr";
import type { ExperienceId } from "../../../shared/theme/experiences";

import {
  RINGBACK_INTERVAL_MS,
  RING_INTERVAL_MS,
  callSoundsAudible,
  createDmCallRinger,
  dmCallNoticeText,
  incomingCallNotice,
  incomingCallToast,
} from "./dmCallAlerts";
import type { DmCallNoticeKind, DmCallStage } from "./dmCallModel";

function preferences(overrides: Partial<NotificationPreferences> = {}): NotificationPreferences {
  return { ...DEFAULT_NOTIFICATION_PREFERENCES, ...overrides };
}

describe("when a call's sounds and notification are allowed", () => {
  it("plays sounds only when they are on, above zero and not silenced", () => {
    expect(callSoundsAudible(preferences())).toBe(true);
    expect(callSoundsAudible(preferences({ sounds: false }))).toBe(false);
    expect(callSoundsAudible(preferences({ volume: 0 }))).toBe(false);
    expect(callSoundsAudible(preferences({ doNotDisturb: true }))).toBe(false);
  });

  it("notifies a ring only when the window is unseen, desktop notifications are on, and not silenced", () => {
    expect(incomingCallToast(preferences(), false)).toBe(true);
    expect(incomingCallToast(preferences(), true)).toBe(false);
    expect(incomingCallToast(preferences({ desktop: false }), false)).toBe(false);
    expect(incomingCallToast(preferences({ doNotDisturb: true }), false)).toBe(false);
  });
});

describe("the system notification of a ring", () => {
  it("names the caller", () => {
    const notice = incomingCallNotice(enCatalog.calls, "Aiko Tanaka", true);
    expect(notice.title).toBe("Incoming call from Aiko Tanaka");
    expect(notice.body).toBe(enCatalog.calls.notificationBody);
  });

  it("leaves the caller's name out when message content is hidden", () => {
    const notice = incomingCallNotice(enCatalog.calls, "Aiko Tanaka", false);
    expect(notice.title).toBe("Incoming call");
    expect(`${notice.title} ${notice.body}`).not.toContain("Aiko");
  });

  it("speaks Turkish too", () => {
    expect(incomingCallNotice(trCatalog.calls, "Aiko", true).title).toContain("Aiko");
    expect(incomingCallNotice(trCatalog.calls, "Aiko", false).title).not.toContain("Aiko");
  });
});

describe("the words of a finished call's notice", () => {
  const kinds: [DmCallNoticeKind, string][] = [
    ["busy_incoming", "Aiko called while you were in a call"],
    ["missed", "Missed call from Aiko"],
    ["no_answer", "Aiko didn't answer"],
    ["declined", "Aiko declined the call"],
    ["busy", "Aiko is in another call"],
    ["unavailable", "Aiko can't be reached right now"],
    ["failed", "The call with Aiko ended unexpectedly"],
    ["answered_elsewhere", "You answered on another device"],
  ];

  it.each(kinds)("says %s in English", (kind, words) => {
    expect(dmCallNoticeText(enCatalog.calls, kind, "Aiko")).toBe(words);
  });

  it.each(kinds)("says %s in Turkish, in other words", (kind, words) => {
    const turkish = dmCallNoticeText(trCatalog.calls, kind, "Aiko");
    expect(turkish.length).toBeGreaterThan(0);
    expect(turkish).not.toBe(words);
  });
});

describe("the ringer", () => {
  let prefs: NotificationPreferences;
  let experience: ExperienceId;
  let played: { kind: SoundKind; experience: string; volume: number }[];

  function ringer() {
    const player: SoundPlayer = {
      play(kind, look, volume) {
        played.push({ kind, experience: look, volume });
        return true;
      },
      prime: () => undefined,
    };
    return createDmCallRinger({
      player,
      preferences: () => prefs,
      experience: () => experience,
      every: (tick, ms) => {
        const timer = setInterval(tick, ms);
        return () => clearInterval(timer);
      },
    });
  }

  const kinds = () => played.map((entry) => entry.kind);

  beforeEach(() => {
    vi.useFakeTimers();
    prefs = preferences({ volume: 60 });
    experience = "sky";
    played = [];
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("rings a call that comes in at once and again every phrase, in the look's palette", () => {
    const rings = ringer();
    rings.follow("incoming");
    expect(played).toEqual([{ kind: "ring", experience: "sky", volume: 60 }]);
    vi.advanceTimersByTime(RING_INTERVAL_MS * 3);
    expect(kinds()).toEqual(["ring", "ring", "ring", "ring"]);
    rings.stop();
  });

  it("plays the ringback while a call goes out, and does not start over when it starts to ring", () => {
    const rings = ringer();
    rings.follow("calling");
    vi.advanceTimersByTime(RINGBACK_INTERVAL_MS);
    rings.follow("ringing");
    vi.advanceTimersByTime(RINGBACK_INTERVAL_MS);
    expect(kinds()).toEqual(["ringback", "ringback", "ringback"]);
    rings.stop();
  });

  it.each<DmCallStage | null>(["connecting", "in_call", null])(
    "falls silent once the call is %s",
    (stage) => {
      const rings = ringer();
      rings.follow("incoming");
      rings.follow(stage);
      const before = played.length;
      vi.advanceTimersByTime(RING_INTERVAL_MS * 4);
      expect(played).toHaveLength(before);
    },
  );

  it("swaps a ringback for a ring when the calls change", () => {
    const rings = ringer();
    rings.follow("ringing");
    rings.follow(null);
    rings.follow("incoming");
    expect(kinds()).toEqual(["ringback", "ring"]);
    vi.advanceTimersByTime(RING_INTERVAL_MS);
    expect(kinds()).toEqual(["ringback", "ring", "ring"]);
    rings.stop();
  });

  it("rings once for a stage it already follows", () => {
    const rings = ringer();
    rings.follow("incoming");
    rings.follow("incoming");
    expect(kinds()).toEqual(["ring"]);
    rings.stop();
  });

  it("reads Do Not Disturb, the volume and the look at every phrase", () => {
    const rings = ringer();
    rings.follow("incoming");
    prefs = preferences({ volume: 30, doNotDisturb: true });
    vi.advanceTimersByTime(RING_INTERVAL_MS);
    expect(kinds()).toEqual(["ring"]);

    prefs = preferences({ volume: 30 });
    experience = "relay";
    vi.advanceTimersByTime(RING_INTERVAL_MS);
    expect(played.at(-1)).toEqual({ kind: "ring", experience: "relay", volume: 30 });
    rings.stop();
  });

  it("plays nothing with the sounds off, and stops for good on stop", () => {
    prefs = preferences({ sounds: false });
    const rings = ringer();
    rings.follow("incoming");
    vi.advanceTimersByTime(RING_INTERVAL_MS * 2);
    expect(played).toEqual([]);

    prefs = preferences();
    rings.stop();
    vi.advanceTimersByTime(RING_INTERVAL_MS * 2);
    expect(played).toEqual([]);
  });
});
