import { describe, expect, it } from "vitest";
import { enCatalog } from "../../../i18n/catalogs/en";

import {
  confirmPairingReturn,
  formatPairingCountdown,
  pairingExpiryAnnouncement,
  pairingSecondsLeft,
} from "./model";

describe("pairing presentation model", () => {
  it("only accepts a confirmed return for the same unfinished pairing", async () => {
    const text = enCatalog.onboarding;
    expect(await confirmPairingReturn(async (request) => {
      expect(request.tone).toBe("danger");
      expect(request.description).toContain("keys");
      expect(request.target?.key).toBe("joining");
      return { status: "cancelled" };
    }, text, "joining", () => true)).toBe(false);
    expect(await confirmPairingReturn(async () => ({ status: "confirmed" }),
      text, "joining", () => false)).toBe(false);
    expect(await confirmPairingReturn(async () => ({ status: "confirmed" }),
      text, "joining", () => true)).toBe(true);
  });

  it("derives bounded countdown from backend expiry", () => {
    expect(pairingSecondsLeft(61_001, 1_000)).toBe(61);
    expect(formatPairingCountdown(61)).toBe("1:01");
    expect(pairingSecondsLeft(1_000, 1_001)).toBe(0);
    expect(formatPairingCountdown(-1)).toBe("0:00");
  });

  it("announces bounded expiry thresholds without per-second chatter", () => {
    expect(pairingExpiryAnnouncement(61)).toBeNull();
    expect(pairingExpiryAnnouncement(60)).toBe("one_minute");
    expect(pairingExpiryAnnouncement(30)).toBe("thirty_seconds");
    expect(pairingExpiryAnnouncement(10)).toBe("ten_seconds");
    expect(pairingExpiryAnnouncement(0)).toBe("expired");
  });
});
