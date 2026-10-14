import { describe, expect, it } from "vitest";

import { enCatalog } from "./en";
import { trCatalog } from "./tr";
import { presentCommandError } from "../commandErrors";

const UNKNOWN = "TRACE_WITHOUT_BREAKS_012345678901234567890123456789";
describe("routine error copy retains typed reasons without rendering diagnostic codes", () => {
  it.each([["en", enCatalog], ["tr", trCatalog]] as const)("maps %s Space fetch failures to short, distinct current-state sentences", (locale, catalog) => {
    const codes = ["scoped_attachment_content_unavailable", "scoped_attachment_no_connected_peer", "scoped_attachment_peers_refused", "scoped_attachment_transfers_failed"];
    const messages = codes.map((code) => catalog.scopedSpaces.errorMessage(code));
    expect(new Set(messages).size).toBe(codes.length);
    expect(messages[1]).toBe(locale === "en" ? "Connected members cannot provide this file. Retry when a member with the file is online." : "Bağlı üyeler bu dosyayı sağlayamıyor. Dosyaya sahip bir üye çevrimiçiyken yeniden deneyin.");
    for (const [index, message] of messages.entries()) {
      const presentation = presentCommandError(locale, codes[index]);
      expect(presentation.message).not.toContain(codes[index]);
      if (presentation.detailCode !== null) expect(message).toContain(presentation.detailCode);
      expect(presentation.message.length).toBeLessThan(185);
    }
    expect(catalog.scopedSpaces.errorMessage("scoped_no_channel_access")).not.toBe(messages[1]);
    expect(catalog.scopedSpaces.errorMessage("scoped_storage_unavailable")).not.toBe(messages[1]);
  });

  it.each([["en", enCatalog], ["tr", trCatalog]] as const)("does not assert that a %s unreachable sender is offline", (locale, catalog) => {
    const unavailable = catalog.dmFiles.errorMessage("dm_attachment_sender_unreachable");
    expect(unavailable).toBe(locale === "en" ? "The sender's device cannot be reached. Ask them to keep Yappers open, then retry." : "Gönderenin cihazına ulaşılamıyor. Yappers'ı açık tutmasını isteyip yeniden deneyin.");
    expect(unavailable).not.toMatch(/is offline|çevrimdışı/);
    expect(catalog.dmFiles.errorMessage("dm_attachment_corrupt")).not.toBe(unavailable);
    expect(catalog.dmFiles.errorMessage("dm_attachment_storage_unavailable")).not.toBe(unavailable);
    expect(catalog.dmFiles.errorMessage("dm_attachment_contact_unavailable")).not.toBe(unavailable);
    expect(catalog.dmFiles.errorMessage("dm_attachment_transfer_failed")).not.toContain(locale === "en" ? "continues where" : "kaldığı yerden");
  });

  it.each([["en", enCatalog], ["tr", trCatalog]] as const)("tells a %s peer that needs to update apart from an unreachable one", (locale, catalog) => {
    const generic = catalog.scopedSpaces.errorMessage("peer_needs_update");
    const sender = catalog.dmFiles.errorMessage("peer_needs_update");
    expect(generic).toBe(locale === "en" ? "The other person's app needs an update. Ask them to update Yappers." : "Diğer kişinin uygulaması güncellenmeli. Yappers'ı güncellemesini isteyin.");
    expect(sender).toBe(generic);
    expect(catalog.calls.peerNeedsUpdate("Aiko")).toBe(locale === "en" ? "Aiko needs to update Yappers for this." : "Aiko bunun için Yappers'ı güncellemeli.");
    expect(sender).not.toBe(catalog.dmFiles.errorMessage("dm_attachment_sender_unreachable"));
    expect(generic).not.toBe(catalog.scopedSpaces.errorMessage("scoped_attachment_transfers_failed"));
    expect(catalog.activity.deliveryReason("peer_needs_update")).not.toBe(catalog.activity.deliveryReason("peer_unreachable"));
    for (const message of [generic, sender]) expect(message).not.toContain("peer_needs_update");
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
