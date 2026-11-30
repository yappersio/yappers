import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { parseMailboxChecks, type MailboxSettings } from "../../bridge/mailboxSettingsBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { typedTextMatches } from "../../shared/ui/overlay/confirmQueue";
import { MailboxSettingsView, mailboxChangeInput, mailboxChecksPassed } from "./SettingsMailboxSection";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const settings: MailboxSettings = { accountId: "a".repeat(64), canChange: true, pendingDevices: 0, status: "configured", deliveryHealth: "healthy", signup: null,
  choice: "operator", customSources: null, operatorAvailable: true, configuredStores: ["b".repeat(32)], unavailableStores: [] };
function markup(locale: "en" | "tr", current = settings) {
  return renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>
    <MailboxSettingsView settings={current} loading={false} loadError={null} onRetry={() => {}} />
  </I18nProvider>);
}
const switchText = (locale: "en" | "tr") => (locale === "tr" ? trCatalog : enCatalog).mailbox.switch;
describe.each(["en", "tr"] as const)("mailbox change in %s", locale => {
  it("puts administration in collapsed Advanced with all three choices", () => {
    const html = markup(locale);
    const text = switchText(locale);
    expect(html).toContain(text.advanced);
    expect(html).toContain('aria-expanded="false"');
    expect(html).toContain('hidden=""');
    for (const copy of [text.operator, text.custom, text.mixed, text.recommend, text.probe]) expect(html).toContain(copy);
    expect(html).toContain(settings.accountId);
  });
  it("shows the account ID but requires the main device for a change", () => {
    const html = markup(locale, { ...settings, canChange: false });
    expect(html).toContain(switchText(locale).main);
    expect(html).toContain(settings.accountId);
    expect(html).not.toContain('value="custom"');
  });
  it("shows calm signup progress and a busy note past 14 bits", () => {
    const text = (locale === "tr" ? trCatalog : enCatalog).mailbox.signup;
    const quiet = markup(locale, { ...settings, signup: { bits: 12, startedAt: 1_700_000_000_000 } });
    expect(quiet).toContain(text.progress);
    expect(quiet).not.toContain(text.busy);
    expect(quiet).toContain('role="status"');
    expect(quiet).toContain('role="progressbar"');
    expect(markup(locale, { ...settings, signup: { bits: 14, startedAt: 1_700_000_000_000 } }))
      .not.toContain(text.busy);
    const busy = markup(locale, { ...settings, signup: { bits: 15, startedAt: 1_700_000_000_000 } });
    expect(busy).toContain(text.progress);
    expect(busy).toContain(text.busy);
    const pending = markup(locale, { ...settings, status: "setup_pending", signup: { bits: 12, startedAt: 1_700_000_000_000 } });
    expect(pending).not.toContain((locale === "tr" ? trCatalog : enCatalog).mailbox.setupPending);
    const idle = markup(locale);
    expect(idle).toContain('data-state="closed"');
    expect(idle).not.toContain(text.progress);
  });
  it("uses the precise case-sensitive typed phrase and all six check labels", () => {
    const text = switchText(locale);
    expect(typedTextMatches(text.phrase, text.phrase)).toBe(true);
    expect(typedTextMatches(text.phrase.toLowerCase(), text.phrase)).toBe(false);
    expect(text.summary.length).toBeGreaterThan(200);
    expect(text.labels).toHaveLength(6);
  });
});
it("requires all six checks on every provider", () => {
  const passed = { store: "a", passed: 63, reason: null, checkedAt: 10 } as const;
  expect(mailboxChecksPassed([])).toBe(false);
  expect(mailboxChecksPassed([passed])).toBe(true);
  expect(mailboxChecksPassed([passed, { ...passed, passed: 31, reason: "check_failed" }])).toBe(false);
  expect(mailboxChecksPassed([{ ...passed, reason: "check_failed" }])).toBe(false);
});
it("refuses an ambiguous multi-server paste before sending a command", async () => {
  const source = { storeId: Array(16).fill(1), serviceKey: Array(32).fill(2), catalogEntry: [3] };
  vi.mocked(invoke).mockClear();
  await expect(mailboxChangeInput("custom", JSON.stringify([source, source]))).rejects.toThrow();
  expect(invoke).not.toHaveBeenCalled();
  expect(await mailboxChangeInput("mixed", JSON.stringify([source]))).toEqual({ choice: "mixed", sources: [source] });
  expect(await mailboxChangeInput("operator", "")).toEqual({ choice: "operator" });
});
it("keeps account refusal and exact provider/time evidence", () => {
  expect(parseMailboxChecks([{ store: Array(16).fill(1), passed: 3, reason: "account_not_allowed", checked_at: 100 }])[0])
    .toEqual({ store: "01".repeat(16), passed: 3, reason: "account_not_allowed", checkedAt: 100 });
  expect(() => parseMailboxChecks([{ store: Array(16).fill(1), passed: 64, reason: null, checked_at: 100 }])).toThrow();
});
