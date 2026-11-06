import { describe, expect, it } from "vitest";
import {
  latestReports,
  queuedReportRefresh,
  nextReportRefresh,
  NO_REPORT_REFRESH,
  reportErrorMessage,
  canSubmit,
  pendingReportSteps,
  reportModerators,
  selectEvidence,
  shortNameList,
  validNote,
  type Evidence,
  type ReportDraft,
} from "./reportModel";
import { reportingMessages as en } from "../../i18n/catalogs/en/reporting";
import { reportingMessages as tr } from "../../i18n/catalogs/tr/reporting";
import { trCatalog } from "../../i18n/catalogs/tr";
const evidence: Evidence[] = Array.from({ length: 9 }, (_, i) => ({
  channelId: "channel",
  messageId: String(i),
  authorId: "author",
  createdAtMs: 1000 + i,
  text: `text ${i}`,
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
    const others = (count: number) => `${count} others`;
    expect(shortNameList(["A", "B", "C"], others, "en")).toBe("A, B, and C");
    expect(shortNameList(["A", "B", "C", "D", "E"], others, "en")).toBe("A, B, and 3 others");
    const long = { ...evidence[0], text: "😀".repeat(4001) };
    const selected = selectEvidence([long], "channel", "0")[0];
    expect([...selected.text]).toHaveLength(4000);
  });
  it("has EN/TR key parity and uses Şikayet separately from notification copy", () => {
    expect(Object.keys(tr)).toEqual(Object.keys(en));
    expect(tr.report).toBe("Şikayet et");
    expect(tr.reports).toBe("Şikayetler");
    expect(JSON.stringify(tr)).not.toMatch(/Bildirim|Şikâyet/u);
  });
});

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

it("names owners, admins and moderating role holders except the excluded", () => {
  const member = (accountId: string, extra: object) =>
    ({ accountId, isOwner: false, isAdmin: false, roleIds: [], ...extra }) as never;
  const roles = [
    { roleId: "mod", permissions: ["kick"] },
    { roleId: "fan", permissions: ["send_messages"] },
  ] as never;
  const members = [
    member("owner", { isOwner: true }),
    member("admin", { isAdmin: true }),
    member("mod", { roleIds: ["fan", "mod"] }),
    member("fan", { roleIds: ["fan"] }),
    member("target", { isAdmin: true }),
  ];
  expect(reportModerators(members, roles, ["target", null]).map((m) => m.accountId)).toEqual([
    "owner",
    "admin",
    "mod",
  ]);
});

it("gives a full report book its own short EN/TR copy", () => {
  for (const text of [en, tr]) {
    expect(reportErrorMessage({ code: "scoped_space_full" }, text)).toBe(text.spaceFull);
    expect(reportErrorMessage({ code: "scoped_send_paced" }, text)).toBe(text.paced);
    expect(reportErrorMessage({ code: "scoped_report_target_staff" }, text)).toBe(text.staff);
    expect(reportErrorMessage({ code: "scoped_rejected" }, text)).toBe(text.error);
    expect(text.spaceFull).not.toBe(text.error);
  }
});

it("keeps invalidations and Load more, using the refreshed cursor in order", () => {
  let pending = NO_REPORT_REFRESH;
  for (const cursor of ["old-next", null, null]) pending = queuedReportRefresh(pending, cursor);
  const [refresh, remaining] = nextReportRefresh(pending, "stale-next");
  expect(refresh).toBe(null);
  const [more, empty] = nextReportRefresh(remaining, "fresh-next");
  expect(more).toBe("fresh-next");
  expect(empty).toEqual(NO_REPORT_REFRESH);
  expect(nextReportRefresh(remaining, null)[0]).toBe(false);
  expect(nextReportRefresh(NO_REPORT_REFRESH, "next")[0]).toBe(false);
});

it("keeps one row per report, the later page's copy in its new place", () => {
  const row = (reportId: string, state: string) => ({ reportId, state });
  expect(latestReports([row("a", "open"), row("b", "open"), row("a", "dismissed")]))
    .toEqual([row("b", "open"), row("a", "dismissed")]);
});
