import { describe, expect, it } from "vitest";

import { enCatalog } from "./en";
import { trCatalog } from "./tr";

const UNKNOWN = "TRACE_WITHOUT_BREAKS_012345678901234567890123456789";
describe("routine error copy retains typed reasons without rendering diagnostic codes", () => {
  it.each([["en", enCatalog], ["tr", trCatalog]] as const)("maps %s Space fetch failures to short, distinct current-state sentences", (locale, catalog) => {
    const codes = ["scoped_attachment_content_unavailable", "scoped_attachment_no_connected_peer", "scoped_attachment_peers_refused", "scoped_attachment_transfers_failed"];
    const messages = codes.map((code) => catalog.scopedSpaces.errorMessage(code));
    expect(new Set(messages).size).toBe(codes.length);
    expect(messages[1]).toBe(locale === "en" ? "This file is unavailable from connected Space members right now." : "Dosya şu an bağlı Space üyelerinden indirilemiyor.");
    for (const [index, message] of messages.entries()) {
      expect(message).not.toContain(codes[index]);
      expect(message.split(".").filter((sentence) => sentence.trim().length > 0)).toHaveLength(1);
    }
    expect(catalog.scopedSpaces.errorMessage("scoped_no_channel_access")).not.toBe(messages[1]);
    expect(catalog.scopedSpaces.errorMessage("scoped_storage_unavailable")).not.toBe(messages[1]);
  });

  it.each([["en", enCatalog], ["tr", trCatalog]] as const)("does not assert that a %s unreachable sender is offline", (locale, catalog) => {
    const unavailable = catalog.dmFiles.errorMessage("dm_attachment_sender_unreachable");
    expect(unavailable).toBe(locale === "en" ? "This file is unavailable from the sender's devices right now." : "Dosya şu an gönderenin cihazlarından indirilemiyor.");
    expect(catalog.dmFiles.errorMessage("dm_attachment_corrupt")).not.toBe(unavailable);
    expect(catalog.dmFiles.errorMessage("dm_attachment_storage_unavailable")).not.toBe(unavailable);
    expect(catalog.dmFiles.errorMessage("dm_attachment_contact_unavailable")).not.toBe(unavailable);
    expect(catalog.dmFiles.errorMessage("dm_attachment_transfer_failed")).not.toContain(locale === "en" ? "continues where" : "kaldığı yerden");
  });

  it.each([["en", enCatalog], ["tr", trCatalog]] as const)("never interpolates an unknown routine %s code into user copy", (_locale, catalog) => {
    const texts = [catalog.dmFiles.errorMessage(UNKNOWN), catalog.dmFiles.sendFailed(UNKNOWN),
      catalog.messages.sendFailed(UNKNOWN), catalog.messages.controlFailed(UNKNOWN),
      catalog.messages.historyFailed(UNKNOWN), catalog.home.refreshFailed(UNKNOWN),
      catalog.home.recentActivityFailed(UNKNOWN), catalog.activity.actionError(UNKNOWN),
      catalog.people.relationshipError(UNKNOWN), catalog.shell.switcher.leaveFailed(UNKNOWN)];
    for (const message of texts) { expect(message).not.toContain(UNKNOWN); expect(message.trim().length).toBeGreaterThan(0); }
  });
});
