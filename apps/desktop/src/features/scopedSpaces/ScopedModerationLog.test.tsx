import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { I18nProvider } from "../../i18n/I18nProvider";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { deCatalog } from "../../i18n/catalogs/de";
import { esCatalog } from "../../i18n/catalogs/es";
import { frCatalog } from "../../i18n/catalogs/fr";
import { ptBrCatalog } from "../../i18n/catalogs/pt-BR";
import { parseMarkup, textContent } from "../../test/markup";
import type { ModerationLogPage } from "../../bridge/scopedModerationLogBridge";
import { ScopedModerationLogView } from "./ScopedModerationLog";
import type { ModerationLogState } from "./moderationLogQuery";
const page: ModerationLogPage = { accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1,
  spaceId: "c".repeat(64), capturedAtMs: 1_000, partial: true, nextCursor: "opaque",
  rows: ["effective", "without_effect", "held"].map((status, index) => ({ operationId: `${index}`.repeat(64),
    createdAtMs: 500, actorAccountId: "d".repeat(64), actorDisplayName: index === 2 ? null : "Ada",
    action: "message_deleted", status: status as "effective" | "without_effect" | "held",
    reason: status === "held" ? "awaiting_evidence" : status === "without_effect" ? "rules_without_effect" : null,
    targetAccountId: "e".repeat(64), channelId: "f".repeat(64), targetOperationId: "4".repeat(64), roleId: "5".repeat(64), untilMs: null, joinMax: null, joinPerMinutes: null, voidable: false,
    arrivedAfterRemoval: false })) };
const catalogs = { en: enCatalog, tr: trCatalog, de: deCatalog, es: esCatalog, fr: frCatalog, "pt-BR": ptBrCatalog };
function render(state: ModerationLogState, locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>
    <ScopedModerationLogView state={state} onRefresh={() => {}} onNext={() => {}}
      names={{ accounts: new Map([["e".repeat(64), "Current member"]]), channels: new Map([["f".repeat(64), "Current channel"]]),
        roles: new Map([["5".repeat(64), "Current role"]]) }} />
  </I18nProvider>);
}
describe("moderation log view", () => {
  it.each(["en", "tr"] as const)("shows distinct verdicts, current labels and author time in %s", (locale) => {
    const html = render({ phase: "ready", page, pending: false, errorCode: null, stale: false }, locale);
    const text = textContent(parseMarkup(html)), words = (locale === "en" ? enCatalog : trCatalog).spaceAdmin.moderationLog;
    for (const status of Object.values(words.statuses)) expect(text).toContain(status);
    expect(text).toContain(words.authorTime); expect(text).toContain(words.partial); expect(text).toContain(words.next);
    expect(text).toContain("Current member"); expect(text).toContain("Current channel"); expect(text).toContain("Current role");
    expect(html).toContain('aria-label="' + "e".repeat(64) + '"');
    expect(html).toContain('data-part="viewport"'); expect(text).not.toContain("Rejected");
  });
  it("does not make an empty partial scan a claim that no moderation happened", () => {
    const html = render({ phase: "ready", page: { ...page, rows: [], nextCursor: null }, pending: false, errorCode: null, stale: false });
    const text = textContent(parseMarkup(html));
    expect(text).toContain(enCatalog.spaceAdmin.moderationLog.emptyPage);
    expect(text).toContain(enCatalog.spaceAdmin.moderationLog.partial);
    expect(text).not.toContain(enCatalog.spaceAdmin.moderationLog.next);
  });
  it.each(["loading", "error", "unavailable"] as const)("keeps the bounded viewport but no old names/IDs for %s", (phase) => {
    const html = render({ phase, page, pending: phase === "loading", errorCode: phase === "error" ? "scoped_rejected" : null,
      stale: false });
    expect(html).toContain('data-part="viewport"');
    expect(html).not.toContain("Ada"); expect(html).not.toContain("Current channel");
    expect(html).not.toContain('data-part="row"');
  });
  it("uses the stable identity when a departed target has no currently known name", () => {
    const html = render({ phase: "ready", page: { ...page, rows: [{ ...page.rows[0]!,
      targetAccountId: "9".repeat(64), channelId: null, roleId: null, voidable: false }] }, pending: false, errorCode: null, stale: false });
    expect(html).toContain('aria-label="' + "9".repeat(64) + '"');
    expect(html).not.toContain("Current member");
    expect(html).not.toContain("Current channel");
  });
  it.each(["en", "tr", "de", "es", "fr", "pt-BR"] as const)(
    "notes a record that arrived after its author's removal, and only that one, in %s", (locale) => {
      const rows = [{ ...page.rows[0]!, arrivedAfterRemoval: true }, { ...page.rows[1]! }];
      const html = renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <ScopedModerationLogView state={{ phase: "ready", page: { ...page, rows }, pending: false, errorCode: null,
          stale: false }} onRefresh={() => {}} onNext={() => {}}
          names={{ accounts: new Map(), channels: new Map(), roles: new Map() }} />
      </I18nProvider>);
      const notes = html.match(/data-part="arrived-after-removal"/g) ?? [];
      expect(notes).toHaveLength(1);
      expect(textContent(parseMarkup(html))).toContain(catalogs[locale].scopedSpaces.arrivedAfterRemoval);
    });
  it("tells the reader that newer records may exist without moving them off their page (R2-01)", () => {
    const html = render({ phase: "ready", page, pending: false, errorCode: null, stale: true });
    expect(html).toContain('data-part="stale"');
    expect(html).toContain("Refresh to start over");
  });
});
