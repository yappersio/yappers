import { describe, expect, it } from "vitest";

import { diffCallHistory } from "../../../app/notifications/inboxSourceDiffs";
import { inboxTitleParts } from "../../../app/notifications/inboxRegistry";
import type { DmCallLogEntry } from "../../../bridge/dmCallsBridge";
import { enCatalog } from "../../../i18n/catalogs/en";
import { trCatalog } from "../../../i18n/catalogs/tr";
import { incomingCallNotice } from "./dmCallAlerts";
import { IDLE_DM_CALL_STATE } from "./dmCallModel";
import { createDmCallStore } from "./dmCallStore";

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
    expect(diffCallHistory([{ ...missed, video: undefined }], new Set(), "Ada", 32_000)
      .events[0]!.source).toMatchObject({ type: "call", video: false });
  });

  it("consumes capture in the shared store and suppresses a late connected result after Cancel", () => {
    const store = createDmCallStore();
    store.getState().activateAccount("account");
    const connected = { ...IDLE_DM_CALL_STATE, call: {
      callId: "call", peerAccountId: "peer", direction: "incoming" as const,
      phase: "in_call" as const, video: true, startedAtMs: 1, connectedAtMs: 2,
      peerRinging: false,
    } };
    store.getState().applyState(1, connected);
    expect(store.getState().takeVideoIntent(true, false)).toBe(true);
    expect(store.getState().takeVideoIntent(true, false)).toBe(false);
    store.getState().begin("hangUp");
    store.getState().finish();
    expect(store.getState().takeVideoIntent(true, false)).toBe(false);
    store.getState().applyState(2, IDLE_DM_CALL_STATE);
    expect(store.getState().videoIntent).toBeNull();

    store.getState().beginOutgoing("peer");
    store.getState().cancelOutgoing();
    store.getState().applyState(3, connected);
    store.getState().endOutgoing();
    expect(store.getState().takeVideoIntent(true, false)).toBe(false);
  });
});
