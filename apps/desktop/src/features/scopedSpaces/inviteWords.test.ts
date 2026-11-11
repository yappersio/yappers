import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";

import { INVITE_REVOKED_CODE, INVITE_SKIPPED_CODES } from "./inviteFlow";

const CATALOGS = [
  ["English", enCatalog],
  ["Turkish", trCatalog],
] as const;

describe.each(CATALOGS)("the invite dialog's words in %s", (_language, catalog) => {
  const words = catalog.inviteFlow;
  const LINK = "yapjoin1:AAAA";

  it("ends the invitation text with the link, and leaves the line out without one", () => {
    const withLink = words.share.invitation("Istanbul", "7K2P-9QXM", "Join", LINK);
    const lines = withLink.split("\n");
    expect(lines.at(-1)).toBe(LINK);
    expect(withLink).toContain("Istanbul");
    expect(withLink).toContain("7K2P-9QXM");
    expect(lines.slice(0, -1).every((line) => !line.includes(LINK))).toBe(true);

    const without = words.share.invitation("Istanbul", "7K2P-9QXM", "Join", null);
    expect(without).toContain("7K2P-9QXM");
    expect(without).not.toContain(LINK);
    expect(without.split("\n").length).toBe(lines.length - 2);
  });

  it("names the join button and the code in the text of an old code for one person", () => {
    const text = words.sent.codeInvitation("Istanbul", "ABCD-EF01", "Join it");
    expect(text).toContain("ABCD-EF01");
    expect(text).toContain("Join it");
    expect(text).toContain("Istanbul");
  });

  it("says every state of a sent invite, and every delivery, in its own words", () => {
    const states = ["available", "used", "revoked", "expired", "unusable", "held", "unknown"] as const;
    expect(new Set(states.map((state) => words.sent.state(state))).size).toBe(states.length);
    const deliveries = ["sending", "queued", "delivered", "failed", "unknown"] as const;
    expect(new Set(deliveries.map((delivery) => words.sent.delivery(delivery))).size).toBe(
      deliveries.length,
    );
  });

  it("gives every failure the app can meet a sentence of its own", () => {
    const codes = [
      ...Object.values(INVITE_SKIPPED_CODES),
      INVITE_REVOKED_CODE,
      "scoped_not_found",
      "scoped_not_member",
      "scoped_rejected",
      "scoped_invalid_input",
      "scoped_network_unavailable",
      "packet_payload_too_large",
      "packet_network_unavailable",
      "packet_delivery_failed",
      "delivery_failed",
      "delivery_expired",
      "delivery_unavailable",
      "delivery_ignored",
      "delivery_blocked",
    ];
    const generic = words.sending.failure("something_unheard_of");
    const sentences = codes.map((code) => words.sending.failure(code));
    for (const sentence of sentences) {
      expect(sentence.trim().length).toBeGreaterThan(0);
      expect(sentence).not.toBe(generic);
    }
  });

  it("keeps the actionable copy of a locked key vault and of a full code list", () => {
    expect(words.sending.failure("platform_vault_unavailable")).toBe(
      catalog.scopedSpaces.errorMessage("platform_vault_unavailable"),
    );
    expect(words.sending.failure("space_codes_full")).toBe(catalog.scopedSpaces.errorMessage("space_codes_full"));
  });

  it("says every state of a row in its own words", () => {
    const kinds = ["sending", "queued", "delivered", "failed"] as const;
    const labels = kinds.map((kind) => words.sending.statusLabel(kind));
    expect(new Set(labels).size).toBe(4);
    const details = (["sending", "queued", "delivered"] as const).map((kind) => words.sending.statusDetail(kind));
    expect(new Set(details).size).toBe(3);
  });

  it("does not claim delivery for a queued invite", () => {
    const queued = words.sending.statusDetail("queued");
    const delivered = words.sending.statusDetail("delivered");
    expect(queued).not.toBe(delivered);
    expect(words.summary({ total: 2, delivered: 0, queued: 2, failed: 0, skipped: 0 })).not.toBe(
      words.summary({ total: 2, delivered: 2, queued: 0, failed: 0, skipped: 0 }),
    );
  });
});

describe("the English words that count", () => {
  const words = enCatalog.inviteFlow;

  it("counts people in the Invite button", () => {
    expect(words.picker.invite(0)).toBe("Invite");
    expect(words.picker.invite(1)).toBe("Invite 1 person");
    expect(words.picker.invite(4)).toBe("Invite 4 people");
    expect(words.picker.inviteSelected(1)).toBe("Invite selected");
    expect(words.picker.inviteSelected(4)).toBe("Invite 4 selected");
  });

  it("says how long a code works, in plain words, and never claims a plural for one", () => {
    expect(words.share.works({ unit: "days", count: 6 }, "Oct 5")).toBe("Works for 6 more days (until Oct 5).");
    expect(words.share.works({ unit: "days", count: 1 }, "Oct 5")).toBe("Works for 1 more day (until Oct 5).");
    expect(words.share.works({ unit: "hours", count: 5 }, "2:03 PM")).toBe(
      "Works for 5 more hours (until 2:03 PM).",
    );
    expect(words.share.works({ unit: "minutes", count: 1 }, "2:03 PM")).toBe(
      "Works for 1 more minute (until 2:03 PM).",
    );
    expect(words.share.works({ unit: "expired" }, "Oct 5")).toBe("This code has expired.");
  });

  it("sums a run up in every mix", () => {
    const sum = (delivered: number, queued: number, failed: number) =>
      words.summary({ total: delivered + queued + failed, delivered, queued, failed, skipped: 0 });
    expect(sum(1, 0, 0)).toBe("Invite delivered.");
    expect(sum(3, 0, 0)).toBe("3 invites delivered.");
    expect(sum(0, 1, 0)).toBe("Invite sent. It arrives when they come online.");
    expect(sum(0, 3, 0)).toBe("3 invites sent. They arrive when people come online.");
    expect(sum(2, 1, 0)).toBe("3 invites sent: 2 delivered, 1 on the way.");
    expect(sum(1, 1, 1)).toBe("2 of 3 invites sent, 1 failed. Press Invite to retry.");
  });

  it("titles the toast of a run that ended with the dialog closed", () => {
    expect(words.toastTitle(0)).toBe("Invites sent");
    expect(words.toastTitle(2)).toBe("Some invites didn't go out");
  });
});
