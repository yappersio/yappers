import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { MailboxSettings } from "../../bridge/mailboxSettingsBridge";
import { formatDateTime } from "../../i18n/format";
import { I18nProvider } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { MailboxSettingsView, type MailboxApplyError } from "./SettingsMailboxSection";
import {
  IDLE_ROUTE_TEST,
  toMailboxDraft,
  type MailboxDraft,
  type MailboxRouteTest,
} from "./mailboxSettingsModel";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const saveBar = vi.hoisted(() => ({
  feedback: null as { id: string; tone: string; message: string } | null,
}));

vi.mock("./SettingsPage", async (importOriginal) => {
  const original = await importOriginal<typeof import("./SettingsPage")>();
  return {
    ...original,
    SettingsSaveBar: (props: Parameters<typeof original.SettingsSaveBar>[0]) => {
      saveBar.feedback = props.feedback ?? null;
      return <original.SettingsSaveBar {...props} />;
    },
  };
});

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
  routeTest = IDLE_ROUTE_TEST,
  locale = "en",
}: {
  settings?: MailboxSettings | null;
  draft?: MailboxDraft | null;
  loading?: boolean;
  loadError?: string | null;
  applying?: boolean;
  applyError?: MailboxApplyError | null;
  applied?: boolean;
  routeTest?: MailboxRouteTest;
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
        routeTest={routeTest}
        onDraft={() => {}}
        onTest={() => {}}
        onApply={() => {}}
        onRetry={() => {}}
        onDiscard={() => {}}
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
    expect(operator).toContain("This build of Yappers doesn&#x27;t include an operator&#x27;s mailbox.");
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
    expect(saveBar.feedback?.tone).toBe("error");
    expect(saveBar.feedback?.message).toContain(`You can switch to another one after ${date}`);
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
    expect(saveBar.feedback?.tone).toBe("success");
    expect(saveBar.feedback?.message).toBe("Mailbox settings applied.");
  });

  it("says the operator's mailbox is the default", () => {
    expect(option(render(), "operator")).toContain("The default, run by the people who publish");
  });

  it("says a saved choice waits for the network to start, and no change was applied yet", () => {
    const html = render({
      settings: {
        ...SETTINGS,
        choice: "this_device",
        effective: "operator",
        fallbackReason: "waits_for_network",
      },
      applied: true,
    });
    expect(html).toContain("Your choice is saved. It takes effect the next time");
    expect(html).not.toContain("Mailbox settings applied.");
  });

  it("says another device moved the account's mailbox after the choice", () => {
    const html = render({
      settings: { ...SETTINGS, effective: "other", fallbackReason: "changed_elsewhere" },
    });
    expect(html).toContain("Another device of your account moved the account&#x27;s mailbox");
    expect(html).toContain("Apply your choice again to switch back.");
  });

  it.each([
    ["mailbox_unreachable", "The mailbox didn't answer, so nothing changed."],
    ["mailbox_not_a_mailbox", "but it isn't a Yappers mailbox, so nothing changed."],
  ])("explains the refusal %s", (code, sentence) => {
    render({
      draft: { choice: "custom", customText: "{}" },
      applyError: { kind: "refused", code },
    });
    expect(saveBar.feedback?.tone).toBe("error");
    expect(saveBar.feedback?.message).toContain(sentence);
  });

  it("says the route is being checked while a custom mailbox applies", () => {
    const custom = { choice: "custom", customText: "{}" } as const;
    expect(render({ draft: custom, applying: true })).toContain(
      "Checking that the mailbox answers...",
    );
    expect(render({ applying: true })).not.toContain("Checking that the mailbox answers");
  });

  it("offers a test of the pasted route, and only for a custom mailbox", () => {
    const custom = render({ draft: { choice: "custom", customText: "{}" } });
    expect(custom).toContain('data-part="route-actions"');
    expect(custom).toContain(">Test<");
    expect(render()).not.toContain('data-part="route-actions"');
  });

  it("shows a test's outcome beside the text it ran on, and no other", () => {
    const text = '{"endpoint_id":"x"}';
    const draft: MailboxDraft = { choice: "custom", customText: text };
    const connected = render({
      draft,
      routeTest: { kind: "connected", text, connectMs: 1_284 },
    });
    expect(connected).toContain("The mailbox answered in 1,284 ms.");
    expect(connected).toContain('data-tone="success"');

    for (const [error, sentence] of [
      ["invalid_route", "Yappers can&#x27;t use this route on this network."],
      ["unreachable", "The mailbox didn&#x27;t answer. Check the route"],
      ["not_a_mailbox", "Something answered at this address, but it isn&#x27;t a Yappers mailbox."],
      ["unavailable", "The mailbox couldn&#x27;t be tested right now."],
    ] as const) {
      const failed = render({ draft, routeTest: { kind: "failed", text, error } });
      expect(failed).toContain(sentence);
      expect(failed).toContain('data-tone="error"');
    }
    expect(render({ draft, routeTest: { kind: "refused", text, error: "not_json" } })).toContain(
      "This isn&#x27;t valid JSON.",
    );
    expect(render({ draft, routeTest: { kind: "testing", text } })).toContain("Testing...");

    // The field was edited since: the old outcome is gone.
    const edited = render({
      draft: { ...draft, customText: `${text} ` },
      routeTest: { kind: "connected", text, connectMs: 5 },
    });
    expect(edited).not.toContain("The mailbox answered");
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

  it("speaks Turkish about a saved choice, a moved card, a refusal and a test", () => {
    const waiting = render({
      locale: "tr",
      settings: { ...SETTINGS, fallbackReason: "waits_for_network" },
    });
    expect(waiting).toContain("Seçimin kaydedildi.");
    expect(
      render({ locale: "tr", settings: { ...SETTINGS, fallbackReason: "changed_elsewhere" } }),
    ).toContain("başka bir cihazı");
    render({
      locale: "tr",
      draft: { choice: "custom", customText: "{}" },
      applyError: { kind: "refused", code: "mailbox_unreachable" },
    });
    expect(saveBar.feedback?.message).toContain("Posta kutusu yanıt vermedi");
    const text = "{}";
    const tested = render({
      locale: "tr",
      draft: { choice: "custom", customText: text },
      routeTest: { kind: "failed", text, error: "not_a_mailbox" },
    });
    expect(tested).toContain(">Dene<");
    expect(tested).toContain("bu bir Yappers posta kutusu değil");
  });
});
