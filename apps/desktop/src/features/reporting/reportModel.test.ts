import { describe, expect, it } from "vitest";
import {
  canSubmit,
  evidenceCheck,
  pendingReportSteps,
  reportEmail,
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
  id: "ab".repeat(32),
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
  email: false,
  block: false,
});
describe("report privacy and pure logic", () => {
  it("retries only unfinished actions after partial failure, keeping the report id", () => {
    const d = {
      ...draft(),
      target: { ...draft().target, spaceId: "space" },
      block: true,
      email: true,
    };
    expect(pendingReportSteps(d, { saved: false, blocked: false })).toEqual([
      "save",
      "block",
      "email",
    ]);
    expect(pendingReportSteps(d, { saved: true, blocked: false })).toEqual(["block", "email"]);
    expect(pendingReportSteps(d, { saved: true, blocked: true })).toEqual(["email"]);
    expect(d.id).toBe("ab".repeat(32));
  });
  it("requires a real local or moderator action and handles Unicode scalar bounds", () => {
    expect(canSubmit(draft())).toBe(false);
    expect(canSubmit({ ...draft(), email: true })).toBe(true);
    expect(canSubmit({ ...draft(), block: true })).toBe(true);
    expect(validNote("😀".repeat(500))).toBe(true);
    expect(validNote("a".repeat(501))).toBe(false);
    expect(validNote("\uD800")).toBe(false);
    expect(() => reportEmail({ ...draft(), note: "\uD800" }, "Spam")).not.toThrow();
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
  it("omits texts without opt-in and encodes untrusted note text within the body", () => {
    const d = draft();
    d.note = "&bcc=attacker@example.test\nsubject=changed";
    const mail = reportEmail(d, "Spam");
    expect(mail.body).not.toContain("text 0");
    expect(mail.uri).toContain("%26bcc%3D");
    expect(mail.uri).toMatch(/^mailto:abuse@yappers.io\?subject=/);
    const full = reportEmail({ ...d, include: true }, "Spam");
    expect(full.body).toContain("text 0");
    expect(full.body).toContain("1970-01-01");
    expect(full.body).not.toContain("Account: author");
    const huge = reportEmail(
      {
        ...d,
        include: true,
        target: { ...d.target, evidence: [{ ...evidence[0], text: "😀".repeat(4000) }] },
      },
      "Spam",
    );
    expect(huge.uri).toBe(null);
    expect(huge.body).toContain("😀".repeat(4000));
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
