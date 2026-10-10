import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { RelaySettings, RelayStatus } from "../../bridge/relaySettingsBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { NetworkSettingsView } from "./SettingsNetworkSection";
import {
  relayDraftReducer,
  toRelayDraft,
  type RelayApplyError,
  type RelayDraft,
} from "./relaySettingsModel";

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

const RELAY = "https://relay.example.org/";

const DEFAULT_SETTINGS: RelaySettings = {
  choice: "default",
  urls: [],
  status: { kind: "default", home: null, seq: 1 },
  applies: true,
};

const CUSTOM_SETTINGS: RelaySettings = {
  choice: "custom",
  urls: [RELAY, "https://second.example.org/"],
  status: { kind: "custom", home: RELAY, seq: 1 },
  applies: true,
};

function render({
  settings = DEFAULT_SETTINGS,
  status,
  draft,
  loading = false,
  loadError = null,
  applying = false,
  applyError = null,
  applied = false,
  locale = "en",
}: {
  settings?: RelaySettings | null;
  status?: RelayStatus | null;
  draft?: RelayDraft;
  loading?: boolean;
  loadError?: string | null;
  applying?: boolean;
  applyError?: RelayApplyError | null;
  applied?: boolean;
  locale?: "en" | "tr";
} = {}) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <NetworkSettingsView
        settings={settings}
        status={status === undefined ? (settings?.status ?? null) : status}
        draft={draft ?? toRelayDraft(settings ?? DEFAULT_SETTINGS)}
        dirty={false}
        loading={loading}
        loadError={loadError}
        applying={applying}
        applyError={applyError}
        applied={applied}
        onChoose={() => {}}
        onEdit={() => {}}
        onAdd={() => {}}
        onRemove={() => {}}
        onTest={() => {}}
        onApply={() => {}}
        onRetry={() => {}}
        onDiscard={() => {}}
      />
    </I18nProvider>,
  );
}

/** The markup of one relay field, found by its position. */
function field(html: string, position: number): string {
  const start = html.indexOf(`data-relay-field="${position}"`);
  expect(start).toBeGreaterThanOrEqual(0);
  const next = html.indexOf("data-relay-field=", start + 1);
  return html.slice(start, next === -1 ? undefined : next);
}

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

describe("NetworkSettingsView", () => {
  it("shows loading, then a load failure", () => {
    expect(render({ settings: null, loading: true })).toContain("Loading");
    const failed = render({ settings: null, loadError: "relay_settings_unavailable" });
    expect(failed).toContain("Network settings couldn&#x27;t be loaded.");
    expect(failed).not.toContain("<form");
  });

  it("offers the default relays, checked, with no relay fields and the explanation", () => {
    const html = render();
    expect(checked(option(html, "default"))).toBe(true);
    expect(checked(option(html, "custom"))).toBe(false);
    expect(html).not.toContain("data-relay-field");
    expect(html).toContain("Others still reach you whichever relays they use.");
    expect(html).toContain("Using the default relays.");
  });

  it("says the default relays are Yappers's own first, then n0's", () => {
    const html = render();
    expect(option(html, "default")).toContain(
      "Yappers&#x27;s relay (relay.example.net) first, then n0&#x27;s public relays",
    );
    expect(option(render({ locale: "tr" }), "default")).toContain(
      "Önce Yappers&#x27;ın sunucusu (relay.example.net)",
    );
  });

  it("shows one field per custom relay, each with a test and a remove button", () => {
    const html = render({ settings: CUSTOM_SETTINGS });
    expect(checked(option(html, "custom"))).toBe(true);
    expect(field(html, 1)).toContain(`value="${RELAY}"`);
    expect(field(html, 1)).toContain("Relay 1");
    expect(field(html, 2)).toContain("Remove relay 2");
    expect(html.match(/>Test</g)).toHaveLength(2);
    expect(html).toContain("Add a relay");
    expect(html).toContain("Using your relay (relay.example.org).");
  });

  it("offers no fourth relay and no removal of the only one", () => {
    const three = render({
      settings: {
        ...CUSTOM_SETTINGS,
        urls: [RELAY, "https://b.example.org/", "https://c.example.org/"],
      },
    });
    expect(three).not.toContain("Add a relay");
    const one = render({ settings: { ...CUSTOM_SETTINGS, urls: [RELAY] } });
    expect(one).not.toContain("Remove relay");
  });

  it("names a refused URL at its own field", () => {
    const html = render({
      settings: CUSTOM_SETTINGS,
      applyError: { kind: "field", entry: 1, error: "scheme" },
    });
    expect(field(html, 1)).not.toContain('aria-invalid="true"');
    expect(field(html, 2)).toContain('aria-invalid="true"');
    expect(field(html, 2)).toContain("Only a relay on this computer may use http://.");
  });

  it("shows list errors at the fields and sends write refusals to the save bar", () => {
    expect(
      render({ settings: CUSTOM_SETTINGS, applyError: { kind: "list", error: "empty" } }),
    ).toContain("Add at least one relay.");
    render({
      settings: CUSTOM_SETTINGS,
      applyError: { kind: "refused", code: "relay_settings_unavailable" },
    });
    expect(saveBar.feedback?.tone).toBe("error");
    expect(saveBar.feedback?.message).toBe(
      "Network settings can't be changed right now. Try again.",
    );
  });

  it("shows each test's outcome at its field", () => {
    let draft = toRelayDraft(CUSTOM_SETTINGS);
    const [first, second] = draft.fields;
    draft = relayDraftReducer(draft, {
      type: "test",
      id: first!.id,
      revision: 0,
      test: { kind: "connected", connectMs: 1_284 },
    });
    draft = relayDraftReducer(draft, {
      type: "test",
      id: second!.id,
      revision: 0,
      test: { kind: "failed", error: "unreachable" },
    });
    const html = render({ settings: CUSTOM_SETTINGS, draft });
    expect(field(html, 1)).toContain("Connected in 1,284 ms");
    expect(field(html, 2)).toContain("The relay didn&#x27;t answer.");
    const testing = relayDraftReducer(draft, {
      type: "test",
      id: first!.id,
      revision: 0,
      test: { kind: "testing" },
    });
    expect(field(render({ settings: CUSTOM_SETTINGS, draft: testing }), 1)).toContain(
      "Testing...",
    );
  });

  it.each([
    [{ kind: "custom_connecting", home: null, seq: 1 }, true, "Connecting to your relay..."],
    [
      { kind: "fallback_connecting", home: null, seq: 1 },
      true,
      "Connecting to the default relays...",
    ],
    [
      { kind: "fallen_back", home: "https://default.example.org/", seq: 1 },
      true,
      "Your relay isn&#x27;t answering, so Yappers is using the default relays.",
    ],
    [{ kind: "off", home: null, seq: 1 }, true, "Relays are off while the network isn&#x27;t running."],
    [{ kind: "off", home: null, seq: 1 }, false, "Relays are off on the local network."],
  ] as [RelayStatus, boolean, string][])("says %j in English", (status, applies, line) => {
    expect(render({ settings: { ...DEFAULT_SETTINGS, applies }, status })).toContain(line);
  });

  it("speaks Turkish, status lines included", () => {
    const html = render({ locale: "tr", settings: CUSTOM_SETTINGS });
    expect(html).toContain("Aktarma sunucuları");
    expect(html).toContain("Kendi aktarma sunucuların");
    expect(html).toContain("Kendi sunucun kullanılıyor (relay.example.org).");
    expect(render({ locale: "tr" })).toContain("Varsayılan aktarma sunucuları kullanılıyor.");
    expect(
      render({
        locale: "tr",
        status: { kind: "fallen_back", home: "https://default.example.org/", seq: 1 },
      }),
    ).toContain("Sunucun yanıt vermiyor");
    expect(
      render({ locale: "tr", settings: { ...DEFAULT_SETTINGS, applies: false } }),
    ).toContain("Yerel ağda aktarma sunucusu kullanılmıyor.");
    expect(
      render({ locale: "tr", status: { kind: "fallback_connecting", home: null, seq: 2 } }),
    ).toContain("Varsayılan aktarma sunucularına bağlanılıyor...");
  });

  it("holds every control while a choice applies", () => {
    const html = render({ settings: CUSTOM_SETTINGS, applying: true });
    expect(html).toContain('aria-busy="true"');
    expect(html).toMatch(/type="radio"[^>]*disabled/);
    expect(field(html, 1)).toMatch(/<input[^>]*disabled/);
  });
});

describe("the network section's draft", () => {
  it("keeps the custom fields while switching choices", () => {
    const custom = toRelayDraft(CUSTOM_SETTINGS);
    const switched = relayDraftReducer(custom, { type: "choose", choice: "default" });
    expect(switched.choice).toBe("default");
    expect(relayDraftReducer(switched, { type: "choose", choice: "custom" }).fields).toEqual(
      custom.fields,
    );
    expect(toRelayDraft(DEFAULT_SETTINGS).fields.map((entry) => entry.text)).toEqual([""]);
  });

  it("adds up to three fields and never removes the last", () => {
    let draft = toRelayDraft({ ...CUSTOM_SETTINGS, urls: [RELAY] });
    draft = relayDraftReducer(draft, { type: "add" });
    draft = relayDraftReducer(draft, { type: "add" });
    expect(relayDraftReducer(draft, { type: "add" })).toBe(draft);
    expect(draft.fields.map((entry) => entry.text)).toEqual([RELAY, "", ""]);
    expect(new Set(draft.fields.map((entry) => entry.id)).size).toBe(3);
    for (const entry of draft.fields.slice(1)) {
      draft = relayDraftReducer(draft, { type: "remove", id: entry.id });
    }
    expect(draft.fields.map((entry) => entry.text)).toEqual([RELAY]);
    expect(relayDraftReducer(draft, { type: "remove", id: draft.fields[0]!.id })).toBe(draft);
  });

  it("drops a test result that arrives after its field changed or went away", () => {
    let draft = toRelayDraft(CUSTOM_SETTINGS);
    const [first, second] = draft.fields;
    draft = relayDraftReducer(draft, {
      type: "test",
      id: first!.id,
      revision: 0,
      test: { kind: "testing" },
    });
    draft = relayDraftReducer(draft, { type: "edit", id: first!.id, text: "https://new.example.org" });
    expect(draft.fields[0]!.test).toEqual({ kind: "idle" });
    const late = relayDraftReducer(draft, {
      type: "test",
      id: first!.id,
      revision: 0,
      test: { kind: "connected", connectMs: 84 },
    });
    expect(late).toEqual(draft);

    draft = relayDraftReducer(draft, { type: "remove", id: second!.id });
    expect(
      relayDraftReducer(draft, {
        type: "test",
        id: second!.id,
        revision: 0,
        test: { kind: "failed", error: "unreachable" },
      }),
    ).toEqual(draft);

    // A reset numbers its fields on, so a test of a field before it never lands.
    const reset = relayDraftReducer(draft, { type: "reset", settings: CUSTOM_SETTINGS });
    expect(reset.fields.every((entry) => entry.id >= draft.nextId)).toBe(true);
    expect(
      relayDraftReducer(reset, {
        type: "test",
        id: first!.id,
        revision: 0,
        test: { kind: "connected", connectMs: 84 },
      }),
    ).toEqual(reset);
  });
});
