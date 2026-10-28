import { describe, expect, it } from "vitest";
import {
  canSubmit,
  evidenceCheck,
  pendingReportSteps,
  selectEvidence,
  validNote,
  type Evidence,
  type ReportDraft,
} from "./reportModel";
import { reportingMessages as en } from "../../i18n/catalogs/en/reporting";
import { reportingMessages as tr } from "../../i18n/catalogs/tr/reporting";
const evidence: Evidence[] = Array.from({ length: 9 }, (_, i) => ({
  channelId: "channel",
  messageId: String(i),
  authorId: "author",
  createdAtMs: 1000 + i,
  text: `text ${i}`,
  truncated: false,
}));
const draft = (): ReportDraft => ({
  nonce: "cd".repeat(16),
  createdAtMs: 1000,
  target: {
    kind: "message",
    name: "Person",
    spaceId: null,
    spaceName: "",
    accountId: "account",
    channelId: "channel",
    messageId: "8",
    evidence,
  },
  reason: 1,
  note: "note",
  include: false,
  block: false,
});
describe("report privacy and pure logic", () => {
  it("retries only unfinished actions after partial failure, keeping the nonce", () => {
    const d = {
      ...draft(),
      target: { ...draft().target, spaceId: "space" },
      block: true,
    };
    expect(pendingReportSteps(d, { saved: false, blocked: false })).toEqual([
      "save",
      "block",
    ]);
    expect(pendingReportSteps(d, { saved: true, blocked: false })).toEqual(["block"]);
    expect(pendingReportSteps(d, { saved: true, blocked: true })).toEqual([]);
    expect(d.nonce).toBe("cd".repeat(16));
  });
  it("requires a Space moderator destination and handles Unicode scalar bounds", () => {
    expect(canSubmit(draft())).toBe(false);
    expect(canSubmit({ ...draft(), target: { ...draft().target, spaceId: "space" } })).toBe(true);
    expect(canSubmit({ ...draft(), block: true })).toBe(false);
    expect(validNote("😀".repeat(500))).toBe(true);
    expect(validNote("a".repeat(501))).toBe(false);
    expect(validNote("\uD800")).toBe(false);
  });
  it("keeps at most five preceding messages plus the selected anchor in its own conversation", () => {
    const input = [
      ...evidence.slice(0, 4),
      { ...evidence[0], channelId: "other" },
      ...evidence.slice(4),
    ];
    expect(selectEvidence(input, "channel", "7").map((e) => e.messageId)).toEqual([
      "2",
      "3",
      "4",
      "5",
      "6",
      "7",
    ]);
    expect(selectEvidence(input, "other", "8")).toEqual([]);
    const long = { ...evidence[0], text: "😀".repeat(4001) };
    const selected = selectEvidence([long], "channel", "0")[0];
    expect([...selected.text]).toHaveLength(4000);
    expect(selected.truncated).toBe(true);
  });
  it("compares only available canonical evidence without treating uncheckable as a match", () => {
    expect(evidenceCheck(evidence[0], null)).toBe("notCheckable");
    expect(evidenceCheck(evidence[0], evidence[0])).toBe("matches");
    expect(evidenceCheck({ ...evidence[0], text: "forged" }, evidence[0])).toBe("differs");
    expect(evidenceCheck({ ...evidence[0], truncated: true }, evidence[0])).toBe("matches");
  });
  it("has EN/TR key parity and uses Şikayet separately from notification copy", () => {
    expect(Object.keys(tr)).toEqual(Object.keys(en));
    expect(tr.report).toBe("Şikayet et");
    expect(tr.reports).toBe("Şikayetler");
    expect(JSON.stringify(tr)).not.toMatch(/Bildirim|Şikâyet/u);
  });
});

import { trCatalog } from "../../i18n/catalogs/tr";
it("guards all Turkish copy against mojibake and replacement glyphs", () => {
  function inspect(value: unknown) {
    if (typeof value === "string") {
      expect(value).not.toContain("\uFFFD");
      expect(value).not.toMatch(/[\p{L}]\?[\p{L}]/u);
    } else if (value && typeof value === "object") {
      Object.values(value).forEach(inspect);
    }
  }
  inspect(trCatalog);
});
