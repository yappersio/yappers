import { describe, expect, it } from "vitest";

import { diffCallHistory } from "../../../app/notifications/inboxSourceDiffs";
import { inboxTitleParts } from "../../../app/notifications/inboxRegistry";
import type { DmCallLogEntry } from "../../../bridge/dmCallsBridge";
import { enCatalog } from "../../../i18n/catalogs/en";
import { trCatalog } from "../../../i18n/catalogs/tr";
import { incomingCallNotice } from "./dmCallAlerts";

describe("video call flow", () => {
  it("names video rings in both languages, including hidden-content OS notices", () => {
    for (const catalog of [enCatalog, trCatalog]) {
      const text = catalog.calls;
      expect(incomingCallNotice(text, "Ada", true, true).title)
        .toBe(text.notificationVideoTitle("Ada"));
      expect(incomingCallNotice(text, "Ada", false, true).title).toBe(text.incomingVideoCall);
      expect(incomingCallNotice(text, "Ada", true).title).toBe(text.notificationTitle("Ada"));
    }
  });

  it("keeps the missed call kind for the panel title and call back, including catch-up", () => {
    const missed: DmCallLogEntry = {
      callId: "c".repeat(32), peerAccountId: "a".repeat(64), video: true,
      direction: "incoming", outcome: "missed", startedAtMs: 1_000,
      connectedAtMs: null, endedAtMs: 31_000, durationMs: 0,
    };
    const event = diffCallHistory([missed], new Set(), "Ada", 32_000).events[0]!;
    expect(event.source).toMatchObject({ type: "call", video: true });
    for (const [locale, catalog] of [["en", enCatalog], ["tr", trCatalog]] as const) {
      expect(inboxTitleParts(event.kind, locale, event.actor, 1, true).text)
        .toBe(catalog.calls.noticeMissedVideo("Ada"));
    }
  });
});
