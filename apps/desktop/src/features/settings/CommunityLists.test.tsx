import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { invoke } from "@tauri-apps/api/core";

import {
  checkCommunityRelay,
  parseCommunityCatalog,
  type CommunityCatalog,
  type CommunityMailbox,
  type CommunityRelay,
} from "../../bridge/communityCatalogBridge";
import type { RelaySettings } from "../../bridge/relaySettingsBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { enCatalog } from "../../i18n/catalogs/en";
import { liveChecksAllowed, type CommunityCatalogState } from "./communityCatalog";
import { checksOffFor, CommunityMailboxesGroup, CommunityRelaysGroup } from "./CommunityLists";
import { NetworkSettingsView } from "./SettingsNetworkSection";
import {
  draftHasRoomForRelay,
  draftRelayUrls,
  relayDraftReducer,
  toRelayDraft,
  type RelayDraft,
} from "./relaySettingsModel";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const privacy = vi.hoisted(() => ({
  settings: { connectionPrivacy: "standard", configured: true, readFailed: false, applies: true, linkPreviewsDefault: true },
}));

vi.mock("../../bridge/connectionPrivacyBridge", () => ({
  getConnectionPrivacy: vi.fn(async () => ({ ...privacy.settings })),
  setConnectionPrivacy: vi.fn(),
}));

const TEXT = enCatalog.community;

const NORDIC: CommunityRelay = {
  id: "nordic",
  url: "https://relay.nordic.example/",
  region: "Nordics",
  country: "SE",
  operatorName: "Nordic Commons",
  operatorContact: "https://nordic.example/contact",
  notes: "No logs.",
  quicPort: 7842,
};

const HARBOUR: CommunityRelay = { ...NORDIC, id: "harbour", url: "https://relay.harbour.example/", operatorName: "Old Harbour" };

const MAILBOX: CommunityMailbox = {
  id: "nordic",
  region: "Nordics",
  country: "SE",
  operatorName: "Nordic Commons",
  operatorContact: "https://nordic.example/contact",
  notes: null,
  access: "private",
  storeId: "05".repeat(16),
  source: { storeId: Array(16).fill(5), serviceKey: Array(32).fill(6), catalogEntry: [0] },
};

function catalog(overrides: Partial<CommunityCatalog> = {}): CommunityCatalog {
  return {
    privacyBlocked: false,
    fetchedAtMs: Date.UTC(2026, 10, 28),
    generatedAtMs: Date.UTC(2026, 10, 27),
    error: null,
    relays: [NORDIC],
    mailboxes: [MAILBOX],
    retiredRelays: [],
    retiredMailboxes: [],
    ...overrides,
  };
}

function state(value: CommunityCatalog | null, extra: Partial<CommunityCatalogState> = {}): CommunityCatalogState {
  return { catalog: value, loading: false, refreshing: false, failed: false, refresh: () => {}, ...extra };
}

function wrap(node: React.ReactNode) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>{node}</I18nProvider>,
  );
}

function relays(value: CommunityCatalog | null, selected: string[] = [], roomLeft = true) {
  return wrap(
    <CommunityRelaysGroup state={state(value)} selected={selected} roomLeft={roomLeft} disabled={false}
      onToggle={() => {}} probe={async () => null} />,
  );
}

const SETTINGS: RelaySettings = {
  choice: "default",
  urls: [],
  pkarr: null,
  status: { kind: "default", home: null, seq: 1 },
  applies: true,
};

describe("CommunityRelaysGroup", () => {
  it("says who runs a relay and what they can see, with an unticked box", () => {
    const html = relays(catalog());
    expect(html).toContain(TEXT.relaysTitle);
    expect(html).toContain("can never read your messages");
    expect(html).toContain("who you connect to and when, and can slow or drop your traffic");
    expect(html).toContain(TEXT.check);
    expect(html).toContain(TEXT.checkAll);
    expect(html).not.toContain(TEXT.latencyChecking);
    expect(html).toContain(TEXT.operator("Nordic Commons"));
    expect(html).toContain("Nordics (SE)");
    expect(html).toContain("relay.nordic.example");
    expect(html).toContain("No logs.");
    expect(html).toContain(TEXT.useRelay);
    expect(html).toContain(TEXT.contact);
    expect(html).not.toMatch(/type="checkbox"[^>]*checked/u);
  });

  it("ticks a relay the draft names, and explains a full draft instead of ticking more", () => {
    expect(relays(catalog(), [NORDIC.url])).toMatch(/type="checkbox"[^>]*checked/u);
    const full = relays(catalog(), [], false);
    expect(full).toContain(TEXT.relayLimit);
    expect(full).toMatch(/type="checkbox"[^>]*disabled/u);
  });

  it("keeps a selected relay the list dropped, marked no longer listed", () => {
    const html = relays(catalog({ retiredRelays: [HARBOUR] }), [HARBOUR.url]);
    expect(html).toContain(TEXT.operator("Old Harbour"));
    expect(html).toContain(TEXT.noLongerListed);
    expect(html).toContain(TEXT.noLongerListedNote);
  });

  it("in privacy mode says the list is never fetched, and still shows the saved one", () => {
    const html = relays(catalog({ privacyBlocked: true }));
    expect(html).toContain(TEXT.privacyBlocked);
    expect(html).toContain(TEXT.operator("Nordic Commons"));
    expect(html).toContain(TEXT.refresh);
  });

  it("names a failed refresh and an empty list", () => {
    expect(relays(catalog({ error: "bad_signature" }))).toContain(TEXT.error("bad_signature").replaceAll("'", "&#x27;"));
    expect(relays(catalog({ fetchedAtMs: null, relays: [], mailboxes: [] }))).toContain(TEXT.empty);
  });

  it("shows inside the Relays section, below the relay choice", () => {
    const html = wrap(
      <NetworkSettingsView settings={SETTINGS} status={SETTINGS.status} draft={toRelayDraft(SETTINGS)}
        dirty={false} loading={false} loadError={null} applying={false} applyError={null} applied={false}
        onChoose={() => {}} onEdit={() => {}} onAdd={() => {}} onRemove={() => {}} onTest={() => {}}
        onApply={() => {}} onRetry={() => {}} onDiscard={() => {}} community={state(catalog())} />,
    );
    expect(html.indexOf(enCatalog.network.defaultRelays)).toBeLessThan(html.indexOf(TEXT.relaysTitle));
  });
});

describe("CommunityMailboxesGroup", () => {
  function mailboxes(inUse: string[], canChange = true, value = catalog()) {
    return wrap(
      <CommunityMailboxesGroup state={state(value)} inUse={inUse} canChange={canChange} disabled={false}
        onUse={() => {}} probe={async () => null} />,
    );
  }

  it("says what a mailbox operator holds and sees, and offers to use it", () => {
    const html = mailboxes([]);
    expect(html).toContain(TEXT.mailboxesTitle);
    expect(html).toContain("can never read your messages");
    expect(html).toContain("see when your devices connect and how large messages are, and can fail to deliver");
    expect(html).toContain(TEXT.access.private);
    expect(html).toContain(TEXT.useMailbox);
  });

  it("marks the one in use and offers nothing for it, or when this device cannot change", () => {
    const used = mailboxes([MAILBOX.storeId]);
    expect(used).toContain(TEXT.inUse);
    expect(used).not.toContain(TEXT.useMailbox);
    expect(mailboxes([], false)).not.toContain(TEXT.useMailbox);
  });

  it("keeps a mailbox in use that the list dropped, marked no longer listed", () => {
    const html = mailboxes([MAILBOX.storeId], true, catalog({ mailboxes: [], retiredMailboxes: [MAILBOX] }));
    expect(html).toContain(TEXT.noLongerListed);
  });
});

describe("latency checks", () => {
  function setPrivacy(connectionPrivacy: string, applies: boolean) {
    privacy.settings = { ...privacy.settings, connectionPrivacy, applies };
  }

  it("may run only in the standard mode, read live from the backend at the click", async () => {
    setPrivacy("standard", true);
    await expect(liveChecksAllowed()).resolves.toBe(true);
    setPrivacy("private", true);
    await expect(liveChecksAllowed()).resolves.toBe(false);
    setPrivacy("standard", false);
    await expect(liveChecksAllowed()).resolves.toBe(false);
    setPrivacy("standard", true);
  });

  it("are switched off while the known mode is privacy or the local network", () => {
    const base = { ...privacy.settings, connectionPrivacy: "standard" as const };
    expect(checksOffFor(null)).toBe(false);
    expect(checksOffFor(base)).toBe(false);
    expect(checksOffFor({ ...base, connectionPrivacy: "private" })).toBe(true);
    expect(checksOffFor({ ...base, applies: false })).toBe(true);
  });
});

describe("the backend's check command", () => {
  it("reads a refusal by the backend's privacy rule as refused, never as a silent relay", async () => {
    vi.mocked(invoke).mockRejectedValueOnce({ code: "community_check_private" });
    await expect(checkCommunityRelay(NORDIC.url)).resolves.toBe("refused");
    expect(invoke).toHaveBeenLastCalledWith("community_check_relay", { url: NORDIC.url });
    vi.mocked(invoke).mockResolvedValueOnce({ ok: true, connectMs: 42, error: null });
    await expect(checkCommunityRelay(NORDIC.url)).resolves.toBe(42);
    vi.mocked(invoke).mockResolvedValueOnce({ ok: false, connectMs: null, error: "unreachable" });
    await expect(checkCommunityRelay(NORDIC.url)).resolves.toBeNull();
  });
});

describe("the community list in the relay draft", () => {
  const empty = toRelayDraft(SETTINGS);
  const tick = (draft: RelayDraft, url: string, on = true) => relayDraftReducer(draft, { type: "use_listed", url, on });

  it("ticking chooses custom relays and names the relay in the first empty field", () => {
    const draft = tick(empty, NORDIC.url);
    expect(draft.choice).toBe("custom");
    expect(draft.fields.map((field) => field.text)).toEqual([NORDIC.url]);
    expect(draftRelayUrls(draft)).toEqual([NORDIC.url]);
  });

  it("ticking twice names it once; a fourth relay does not fit", () => {
    let draft = tick(tick(empty, NORDIC.url), NORDIC.url);
    expect(draft.fields).toHaveLength(1);
    draft = tick(tick(draft, HARBOUR.url), "https://third.example/");
    expect(draftHasRoomForRelay(draft)).toBe(false);
    expect(tick(draft, "https://fourth.example/")).toBe(draft);
  });

  it("unticking removes it and keeps typed relays; the last one returns to the defaults", () => {
    const typed = relayDraftReducer(relayDraftReducer(empty, { type: "choose", choice: "custom" }), {
      type: "edit", id: empty.fields[0].id, text: "own.example.org",
    });
    const both = tick(typed, NORDIC.url);
    expect(draftRelayUrls(both)).toEqual(["https://own.example.org/", NORDIC.url]);
    expect(draftRelayUrls(tick(both, NORDIC.url, false))).toEqual(["https://own.example.org/"]);
    const back = tick(tick(empty, NORDIC.url), NORDIC.url, false);
    expect(back.choice).toBe("default");
    expect(draftRelayUrls(back)).toEqual([]);
  });
});

describe("parseCommunityCatalog", () => {
  it("reads the host's list and refuses a malformed one", () => {
    const value = catalog();
    expect(parseCommunityCatalog(JSON.parse(JSON.stringify(value)))).toEqual(value);
    expect(() => parseCommunityCatalog({ ...value, error: "hacked" })).toThrow();
    expect(() => parseCommunityCatalog({ ...value, relays: [{ ...NORDIC, url: "http://x/" }] })).toThrow();
    expect(() => parseCommunityCatalog({ ...value, extra: 1 })).toThrow();
  });
});
