import { describe, expect, it } from "vitest";

import { MAX_APP_PASSWORD_BYTES } from "../../bridge/appLockBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import {
  backoffRemainingMs,
  capsLockOn,
  formatClockDate,
  formatClockTime,
  IDLE_LOCK_MINUTES,
  isIdleLockMinutes,
  latestRetryAt,
  lockRefusalKind,
  msUntilNextMinute,
  passwordBytes,
  passwordProblem,
  passwordStrength,
  refusalNeedsFreshStatus,
  refusalText,
  unlockNotice,
  waitParts,
} from "./lockModel";

const en = enCatalog.lock;
const tr = trCatalog.lock;

describe("the wait after a refused entry", () => {
  it("counts what is left of a backoff, and nothing without one or once it has passed", () => {
    expect(backoffRemainingMs(null, 1_000)).toBe(0);
    expect(backoffRemainingMs(5_000, 1_000)).toBe(4_000);
    expect(backoffRemainingMs(1_000, 1_000)).toBe(0);
    expect(backoffRemainingMs(500, 1_000)).toBe(0);
  });

  it("rounds a wait up to whole seconds, so a wait left never says zero", () => {
    expect(waitParts(0)).toEqual({ minutes: 0, seconds: 0 });
    expect(waitParts(1)).toEqual({ minutes: 0, seconds: 1 });
    expect(waitParts(250)).toEqual({ minutes: 0, seconds: 1 });
    expect(waitParts(1_000)).toEqual({ minutes: 0, seconds: 1 });
    expect(waitParts(1_001)).toEqual({ minutes: 0, seconds: 2 });
    expect(waitParts(59_000)).toEqual({ minutes: 0, seconds: 59 });
    expect(waitParts(80_000)).toEqual({ minutes: 1, seconds: 20 });
    // The backend's longest backoff is five minutes.
    expect(waitParts(300_000)).toEqual({ minutes: 5, seconds: 0 });
  });

  it("waits for the later of two backoffs", () => {
    expect(latestRetryAt(null, null)).toBeNull();
    expect(latestRetryAt(4, null)).toBe(4);
    expect(latestRetryAt(null, 9)).toBe(9);
    expect(latestRetryAt(4, 9)).toBe(9);
  });
});

describe("what a password may be", () => {
  it("is refused empty and over 1,024 bytes, and used as typed otherwise", () => {
    expect(passwordProblem("")).toBe("empty");
    expect(passwordProblem("a")).toBeNull();
    expect(passwordProblem("a".repeat(MAX_APP_PASSWORD_BYTES))).toBeNull();
    expect(passwordProblem("a".repeat(MAX_APP_PASSWORD_BYTES + 1))).toBe("too_long");
    // Spaces are part of it: no trimming, no normalization.
    expect(passwordProblem("   ")).toBeNull();
  });

  it("counts bytes, not characters", () => {
    expect(passwordBytes("\u00e9")).toBe(2);
    expect(passwordBytes("\u{1f512}")).toBe(4);
    expect(passwordProblem("\u00e9".repeat(512))).toBeNull();
    expect(passwordProblem("\u00e9".repeat(513))).toBe("too_long");
  });

  it("refuses a huge paste without encoding it", () => {
    expect(passwordProblem("x".repeat(5_000_000))).toBe("too_long");
  });
});

describe("the strength hint", () => {
  it("grades by length, alphabet and repetition, and never as anything for an empty field", () => {
    expect(passwordStrength("").level).toBe("empty");
    expect(passwordStrength("").ratio).toBe(0);
    expect(passwordStrength("hunter2").level).toBe("weak");
    expect(passwordStrength("password").level).toBe("weak");
    expect(passwordStrength("Password").level).toBe("weak");
    expect(passwordStrength("aaaaaaaaaaaaaaaa").level).toBe("weak");
    expect(passwordStrength("123456789012").level).toBe("weak");
    expect(passwordStrength("abcdefghijkl").level).toBe("weak");
    // The bands are strict: it knows no dictionary, so a word or two more moves a phrase up a band.
    expect(passwordStrength("Summer2024!").level).toBe("fair");
    expect(passwordStrength("correct horse battery staple").level).toBe("fair");
    expect(passwordStrength("correct horse battery staple river").level).toBe("good");
    expect(passwordStrength("correct horse battery staple river cloud").level).toBe("strong");
    expect(passwordStrength("q7#Lm9$vZp2&xW4!").level).toBe("strong");
  });

  it("grows the meter with the level", () => {
    const ratios = ["", "hunter2", "Summer2024!", "correct horse battery staple", "q7#Lm9$vZp2&xW4!"].map(
      (value) => passwordStrength(value).ratio,
    );
    expect(ratios).toEqual([...ratios].sort((a, b) => a - b));
    expect(ratios.at(-1)).toBe(1);
  });

  it("counts a Turkish password by its own letters", () => {
    expect(passwordStrength("\u00c7al\u0131\u015fkan-\u00d6\u011frenci-2026").level).not.toBe("weak");
  });
});

describe("Caps Lock", () => {
  it("reads the modifier state of a key event, and is off where the event cannot say", () => {
    expect(capsLockOn({ getModifierState: (key) => key === "CapsLock" })).toBe(true);
    expect(capsLockOn({ getModifierState: () => false })).toBe(false);
    expect(capsLockOn({})).toBe(false);
  });
});

describe("the idle timeout", () => {
  it("offers off, 1, 5, 15, 30 and 60 minutes", () => {
    expect([...IDLE_LOCK_MINUTES]).toEqual([0, 1, 5, 15, 30, 60]);
    expect(isIdleLockMinutes(15)).toBe(true);
    expect(isIdleLockMinutes(10)).toBe(false);
    expect(isIdleLockMinutes("15")).toBe(false);
  });
});

describe("the clock", () => {
  it("changes on the minute, and a whole minute exactly on the boundary", () => {
    expect(msUntilNextMinute(0)).toBe(60_000);
    expect(msUntilNextMinute(1)).toBe(59_999);
    expect(msUntilNextMinute(59_999)).toBe(1);
    expect(msUntilNextMinute(120_000 + 30_000)).toBe(30_000);
  });

  // Noon and half past three UTC on a Wednesday. Every zone-sensitive expectation names its zone.
  const noonUtc = Date.UTC(2026, 6, 15, 12, 0, 0);
  const afternoonUtc = Date.UTC(2026, 6, 15, 15, 30, 0);

  it("writes the time in the language's own style: 12-hour in English, 24-hour in Turkish", () => {
    expect(formatClockTime(noonUtc, "en-US", "UTC")).toMatch(/^12:00\s(AM|PM)$/u);
    expect(formatClockTime(afternoonUtc, "en-US", "UTC")).toMatch(/^3:30\sPM$/u);
    expect(formatClockTime(noonUtc, "tr-TR", "UTC")).toBe("12:00");
    expect(formatClockTime(afternoonUtc, "tr-TR", "UTC")).toBe("15:30");
  });

  it("writes a 24-hour clock's hour in two digits, also just after midnight (test 0.0.1 #31)", () => {
    expect(formatClockTime(Date.UTC(2026, 10, 6, 0, 11), "tr-TR", "UTC")).toBe("00:11");
    expect(formatClockTime(Date.UTC(2026, 10, 6, 0, 11), "en-US", "UTC")).toMatch(/^12:11\sAM$/u);
  });

  it("writes a one-digit local hour as the clock's style does", () => {
    // Noon UTC is 09:00 in Buenos Aires (UTC-3, no daylight saving).
    const zone = "America/Argentina/Buenos_Aires";
    expect(formatClockTime(noonUtc, "tr-TR", zone)).toBe("09:00");
    expect(formatClockTime(noonUtc, "en-US", zone)).toMatch(/^9:00\sAM$/u);
  });

  it("follows the device's own zone when none is named", () => {
    expect(formatClockTime(noonUtc, "en-US")).toMatch(/^\d{1,2}:\d{2}\s(AM|PM)$/u);
    expect(formatClockTime(noonUtc, "tr-TR")).toMatch(/^\d{1,2}:\d{2}$/u);
  });

  it("writes the date in the language's own order and words", () => {
    expect(formatClockDate(noonUtc, "en-US", "UTC")).toBe("Wednesday, July 15");
    const turkish = formatClockDate(noonUtc, "tr-TR", "UTC");
    expect(turkish).toContain("Temmuz");
    expect(turkish).toContain("15");
    expect(formatClockDate(noonUtc, "en-US")).toMatch(/^[A-Z][a-z]+day, July \d{1,2}$/u);
  });
});

describe("what a refusal says", () => {
  it("explains an activity save refusal in EN and TR", () => {
    const refusal = { code: "app_password_activity_not_saved", retryAtMs: null };
    expect(refusalText(en, refusal, 0))
      .toBe("Couldn't save to this device. Free up space and try again.");
    expect(refusalText(tr, refusal, 0))
      .toBe("Bu cihaza kaydedilemedi. Yer açıp tekrar dene.");
  });

  it("names every code the lock commands refuse with, in both languages", () => {
    const codes = [
      "app_password_wrong",
      "app_password_throttled",
      "app_password_current_required",
      "app_password_empty",
      "app_password_too_long",
      "app_locked",
      "app_password_not_set",
      "app_password_no_account",
      "app_password_keystore_unavailable",
      "app_password_keystore_failed",
      "app_password_conflict",
      "app_password_same_as_duress",
      "app_password_restore_pending",
      "app_password_activity_not_saved",
      "backend_unavailable",
    ];
    const fallback = en.refusal("something_else");
    const trFallback = tr.refusal("something_else");
    for (const code of codes) {
      expect(en.refusal(code), code).not.toBe("");
      expect(tr.refusal(code), code).not.toBe("");
      expect(en.refusal(code), code).not.toBe(fallback);
      expect(tr.refusal(code), code).not.toBe(trFallback);
    }
    expect(fallback).toContain("Detail code: something_else");
    expect(fallback).not.toContain("Nothing was changed");
  });

  it("sorts the codes into what the screen does about them", () => {
    expect(lockRefusalKind("app_password_wrong")).toBe("wrong");
    expect(lockRefusalKind("app_password_throttled")).toBe("throttled");
    expect(lockRefusalKind("app_locked")).toBe("locked");
    expect(lockRefusalKind("app_password_not_set")).toBe("not_set");
    expect(lockRefusalKind("app_password_conflict")).toBe("conflict");
    expect(lockRefusalKind("backend_unavailable")).toBe("unavailable");
    expect(lockRefusalKind("deadhand_wiping")).toBe("failed");
    // The three that mean the lock state is not what the screen shows.
    for (const code of ["app_password_not_set", "app_password_conflict", "app_locked"]) {
      expect(refusalNeedsFreshStatus(lockRefusalKind(code))).toBe(true);
    }
    for (const code of ["app_password_wrong", "app_password_empty", "app_password_keystore_failed"]) {
      expect(refusalNeedsFreshStatus(lockRefusalKind(code))).toBe(false);
    }
  });

  it("counts the wait of a wrong or backed-off entry, in seconds and in minutes", () => {
    const wrong = { code: "app_password_wrong", retryAtMs: null };
    expect(refusalText(en, wrong, 0)).toBe("That password is not right.");
    expect(refusalText(en, wrong, 1_000)).toBe("That password is not right. Try again in 1 second.");
    expect(refusalText(en, wrong, 12_000)).toBe("That password is not right. Try again in 12 seconds.");
    expect(refusalText(en, wrong, 60_000)).toBe("That password is not right. Try again in 1 minute.");
    expect(refusalText(en, wrong, 80_000)).toBe(
      "That password is not right. Try again in 1 minute 20 seconds.",
    );
    const throttled = { code: "app_password_throttled", retryAtMs: null };
    expect(refusalText(en, throttled, 4_000)).toBe("Too many wrong passwords. Try again in 4 seconds.");
    expect(refusalText(tr, wrong, 12_000)).toBe("Bu parola do\u011fru de\u011fil. 12 saniye sonra tekrar dene.");
    expect(refusalText(tr, wrong, 80_000)).toBe(
      "Bu parola do\u011fru de\u011fil. 1 dakika 20 saniye sonra tekrar dene.",
    );
  });

  it("adds no wait to a refusal that has none", () => {
    for (const code of ["app_password_empty", "app_password_too_long", "app_locked", "app_password_conflict"]) {
      expect(refusalText(en, { code, retryAtMs: null }, 9_000)).toBe(en.refusal(code));
    }
  });
});

describe("the notice under the password field", () => {
  const wrong = (retryAtMs: number | null) => ({ code: "app_password_wrong", retryAtMs });

  it("says nothing before anything was refused and no backoff holds", () => {
    expect(unlockNotice(en, null, null, 1_000)).toBeNull();
    // A backoff from an earlier run that has passed is no wait.
    expect(unlockNotice(en, null, 500, 1_000)).toBeNull();
  });

  it("counts a refusal's wait down as the clock moves, and names the refusal after it ended", () => {
    const problem = wrong(11_000);
    expect(unlockNotice(en, problem, null, 1_000)).toEqual({
      text: "That password is not right. Try again in 10 seconds.",
      waitMs: 10_000,
      tone: "error",
    });
    expect(unlockNotice(en, problem, null, 8_500)?.text).toBe(
      "That password is not right. Try again in 3 seconds.",
    );
    expect(unlockNotice(en, problem, null, 10_999)?.text).toBe(
      "That password is not right. Try again in 1 second.",
    );
    expect(unlockNotice(en, problem, null, 11_000)).toEqual({
      text: "That password is not right.",
      waitMs: 0,
      tone: "error",
    });
  });

  it("shows a backoff a restart left running before any entry, as a wait alone", () => {
    expect(unlockNotice(en, null, 61_000, 1_000)).toEqual({
      text: "Too many wrong passwords. Try again in 1 minute.",
      waitMs: 60_000,
      tone: "wait",
    });
  });

  it("waits for the later of the refusal's backoff and the status's", () => {
    const notice = unlockNotice(en, wrong(5_000), 9_000, 1_000);
    expect(notice?.waitMs).toBe(8_000);
  });
});
