import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { MailboxSettings } from "../../bridge/mailboxSettingsBridge";
import { formatDateTime } from "../../i18n/format";
import { I18nProvider } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { MailboxSettingsView, type MailboxApplyError } from "./SettingsMailboxSection";
import { toMailboxDraft, type MailboxDraft } from "./mailboxSettingsModel";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const OPERATOR_ID = "d".repeat(64);
const GRACE_ENDS_AT_MS = Date.UTC(2026, 9, 2, 12, 0, 0);

const SETTINGS: MailboxSettings = {
  choice: "operator",
  customRoute: null,
  operatorAvailable: true,
  effective: "operator",
  effectiveEndpointId: OPERATOR_ID,
  fallbackReason: null,
  graceEndsAtMs: null,
};

function render({
  settings = SETTINGS,
  draft,
  loading = false,
  loadError = null,
  applying = false,
  applyError = null,
  applied = false,
  locale = "en",
}: {
  settings?: MailboxSettings | null;
  draft?: MailboxDraft | null;
  loading?: boolean;
  loadError?: string | null;
  applying?: boolean;
  applyError?: MailboxApplyError | null;
  applied?: boolean;
  locale?: "en" | "tr";
} = {}) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <MailboxSettingsView
        settings={settings}
        draft={draft === undefined ? (settings === null ? null : toMailboxDraft(settings)) : draft}
        loading={loading}
        loadError={loadError}
        applying={applying}
        applyError={applyError}
        applied={applied}
        onDraft={() => {}}
        onApply={() => {}}
      />
    </I18nProvider>,
  );
}

/** The markup of one choice's radio row, found by its value. */
function option(html: string, choice: string): string {
  const start = html.indexOf(`value="${choice}"`);
  expect(start).toBeGreaterThanOrEqual(0);
  const from = html.lastIndexOf("<label", start);
  return html.slice(from, html.indexOf("</label>", start));
}

/**
 * Whether a row is the checked one: `\b` excludes `HubRadioGroup`'s own
 * `data-state="unchecked"` (which contains the substring "checked") on every
 * other row, matching only the real `checked` state or input attribute.
 */
function checked(chunk: string): boolean {
  return /\bchecked\b/.test(chunk);
}

describe("MailboxSettingsView", () => {
  it("shows loading until the settings arrive", () => {
    const html = render({ settings: null, loading: true });
    expect(html).toContain("Loading");
    expect(html).not.toContain("<form");
  });

  it("shows a load failure", () => {
    const html = render({ settings: null, loadError: "mailbox_settings_unavailable" });
    expect(html).toContain("Mailbox settings couldn&#x27;t be loaded.");
  });

  it("offers the three mailboxes, the operator's recommended and checked by default", () => {
    const html = render();
    expect(html).toContain("Mailbox");
    const operator = option(html, "operator");
    expect(operator).toContain("The operator&#x27;s mailbox");
    expect(operator).toContain("Recommended");
    expect(checked(operator)).toBe(true);
    expect(operator).not.toContain("disabled");
    const thisDevice = option(html, "this_device");
    expect(thisDevice).toContain(
      "Friends and Space members reach you only while this app is running.",
    );
    expect(checked(thisDevice)).toBe(false);
    expect(checked(option(html, "custom"))).toBe(false);
    expect(html).toContain(`The operator&#x27;s mailbox (${shortId(OPERATOR_ID)})`);
    expect(html).not.toContain("<textarea");
  });

  it("disables the operator's mailbox when this build has none, and says what is used", () => {
    const html = render({
      settings: {
        ...SETTINGS,
        operatorAvailable: false,
        effective: "this_device",
        fallbackReason: "operator_unavailable",
      },
    });
    const operator = option(html, "operator");
    expect(operator).toContain("disabled");
    expect(operator).toContain("This build of Hub doesn&#x27;t include an operator&#x27;s mailbox.");
    expect(html).toContain(`This device (${shortId(OPERATOR_ID)})`);
    expect(html).toContain("so this device&#x27;s own mailbox is used");
  });

  it("shows the custom route field with the stored route for a custom choice", () => {
    const route = {
      endpoint_id: "e".repeat(64),
      direct_addresses: [],
      relay_urls: ["https://relay.example.com/"],
    };
    const html = render({
      settings: { ...SETTINGS, choice: "custom", customRoute: route, effective: "custom" },
    });
    expect(checked(option(html, "custom"))).toBe(true);
    expect(html).toContain("Mailbox route (JSON)");
    expect(html).toContain("<textarea");
    expect(html).toContain("e".repeat(64));
  });

  it("names a malformed custom route at its field, before anything is sent", () => {
    const html = render({
      draft: { choice: "custom", customText: "{" },
      applyError: { kind: "invalid", error: "not_json" },
    });
    expect(html).toContain("This isn&#x27;t valid JSON.");
    expect(html).toContain('aria-invalid="true"');
  });

  it("explains a refusal during a grace with the date it ends", () => {
    const html = render({
      settings: { ...SETTINGS, graceEndsAtMs: GRACE_ENDS_AT_MS },
      draft: { choice: "custom", customText: "{}" },
      applyError: { kind: "refused", code: "mailbox_rotation_in_grace" },
    });
    const date = formatDateTime(GRACE_ENDS_AT_MS, "en-US");
    expect(html).toContain('role="alert"');
    expect(html).toContain(`You can switch to another one after ${date}`);
    expect(html).toContain(`Your previous mailbox is still checked until ${date}.`);
  });

  it("explains a fallback the backend reports and an applied change", () => {
    const customRoute = {
      endpoint_id: "f".repeat(64),
      direct_addresses: [],
      relay_urls: [],
    };
    const html = render({
      settings: {
        ...SETTINGS,
        choice: "custom",
        customRoute,
        effective: "other",
        fallbackReason: "mailbox_not_adopted",
      },
      applied: true,
    });
    expect(html).toContain(`Another mailbox (${shortId(OPERATOR_ID)})`);
    expect(html).toContain("Your chosen mailbox couldn&#x27;t be set up");
    expect(html).toContain("Mailbox settings applied.");
  });

  it("holds every control while a change applies", () => {
    const html = render({ applying: true });
    expect(html).toContain('aria-busy="true"');
    expect(html).toMatch(/type="radio"[^>]*disabled/);
  });

  it("speaks Turkish", () => {
    const html = render({
      locale: "tr",
      settings: { ...SETTINGS, operatorAvailable: false, fallbackReason: "operator_unavailable" },
    });
    expect(html).toContain("Posta kutusu");
    expect(html).toContain("Yalnızca bu cihaz");
    expect(html).toContain("operatör posta kutusu yok");
  });
});
