import { describe, expect, it, vi } from "vitest";

import type { RelaySettingInput, RelaySettings } from "../../bridge/relaySettingsBridge";
import {
  applyRelayDraft,
  checkRelayUrl,
  checkRelayUrls,
  latestRelayStatus,
  relayApplyError,
  relayDraftChanges,
  relayDraftDirty,
  relayDraftDropsCustom,
  relayDraftReducer,
  relayHost,
  relayStatusLine,
  relayStatusTone,
  toRelayDraft,
  withRelayScheme,
  type RelayUrlCheck,
} from "./relaySettingsModel";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const INVALID: RelayUrlCheck = { ok: false, error: "invalid" };
const SCHEME: RelayUrlCheck = { ok: false, error: "scheme" };
const TOO_LONG: RelayUrlCheck = { ok: false, error: "too_long" };

function accepted(url: string): RelayUrlCheck {
  return { ok: true, url };
}

/**
 * The same table as `custom_relay_urls_follow_the_shared_rules` in
 * `crates/hub-net/src/relays/tests.rs`; change both together.
 */
const SHARED_CASES: [string, RelayUrlCheck][] = [
  ["https://relay.example.org", accepted("https://relay.example.org/")],
  ["  https://relay.example.org/  ", accepted("https://relay.example.org/")],
  ["https://RELAY.Example.org:8443/", accepted("https://relay.example.org:8443/")],
  ["https://relay.example.org:443", accepted("https://relay.example.org/")],
  ["https://203.0.113.9", accepted("https://203.0.113.9/")],
  ["http://localhost:3340", accepted("http://localhost:3340/")],
  ["http://127.0.0.1:3340", accepted("http://127.0.0.1:3340/")],
  ["http://[::1]:3340", accepted("http://[::1]:3340/")],
  ["", INVALID],
  ["   ", INVALID],
  ["relay.example.org", INVALID],
  ["https://", INVALID],
  ["https://user:secret@relay.example.org", INVALID],
  ["https://relay.example.org/?token=1", INVALID],
  ["https://relay.example.org/#top", INVALID],
  ["https://relay.example.org/relay", INVALID],
  ["http://relay.example.org", SCHEME],
  ["http://192.0.2.7:3340", SCHEME],
  ["ftp://relay.example.org", SCHEME],
  ["wss://relay.example.org", SCHEME],
  // Nine 60-character labels: a valid host whose URL is over 512 bytes.
  [`https://${`${"a".repeat(60)}.`.repeat(9)}org`, TOO_LONG],
];

const SETTINGS: RelaySettings = {
  choice: "custom",
  urls: ["https://relay.example.org/"],
  pkarr: null,
  status: { kind: "custom", home: "https://relay.example.org/", seq: 1 },
  applies: true,
};

describe("checkRelayUrl", () => {
  it.each(SHARED_CASES)("reads %j as the backend does", (text, expected) => {
    expect(checkRelayUrl(text)).toEqual(expected);
  });

  it("refuses an empty query or fragment, as the backend does", () => {
    expect(checkRelayUrl("https://relay.example.org/?")).toEqual(INVALID);
    expect(checkRelayUrl("https://relay.example.org/#")).toEqual(INVALID);
  });
});

describe("checkRelayUrls", () => {
  it("takes one to three distinct relays", () => {
    expect(checkRelayUrls([])).toEqual({ ok: false, error: "empty", entry: null });
    expect(
      checkRelayUrls([
        "https://a.example.org",
        "https://b.example.org",
        "https://c.example.org",
        "https://d.example.org",
      ]),
    ).toEqual({ ok: false, error: "too_many", entry: null });
    expect(
      checkRelayUrls(["https://a.example.org", "https://b.example.org", "https://c.example.org"]),
    ).toEqual({
      ok: true,
      urls: ["https://a.example.org/", "https://b.example.org/", "https://c.example.org/"],
    });
    expect(checkRelayUrls(["https://a.example.org", "https://A.example.org:443/"])).toEqual({
      ok: false,
      error: "duplicate",
      entry: 1,
    });
    expect(checkRelayUrls(["https://a.example.org", "http://relay.example.org"])).toEqual({
      ok: false,
      error: "scheme",
      entry: 1,
    });
  });
});

describe("withRelayScheme", () => {
  it("adds https to a bare host, http to a loopback one, and leaves the rest to the rules", () => {
    const cases: [string, string][] = [
      ["relay.example.org", "https://relay.example.org"],
      ["  relay.example.org:8443/ ", "https://relay.example.org:8443/"],
      ["localhost:3340", "http://localhost:3340"],
      ["127.0.0.1:3340", "http://127.0.0.1:3340"],
      ["[::1]:3340", "http://[::1]:3340"],
      ["[2001:db8::7]", "https://[2001:db8::7]"],
      ["https://relay.example.org", "https://relay.example.org"],
      ["http://relay.example.org", "http://relay.example.org"],
      ["relay", "relay"],
      ["relay.example.org/path", "relay.example.org/path"],
      ["", ""],
    ];
    for (const [text, expected] of cases) expect(withRelayScheme(text), text).toBe(expected);
  });

  it("lets a bare host pass the shared rules, but never a refused scheme", () => {
    expect(checkRelayUrls(["relay.example.org", "localhost:3340"])).toEqual({
      ok: true,
      urls: ["https://relay.example.org/", "http://localhost:3340/"],
    });
    expect(checkRelayUrls(["http://relay.example.org"])).toEqual({
      ok: false,
      error: "scheme",
      entry: 0,
    });
    expect(checkRelayUrls(["relay"])).toEqual({ ok: false, error: "invalid", entry: 0 });
  });
});

describe("relayStatusLine", () => {
  it("says what the relays do", () => {
    expect(relayStatusLine({ kind: "custom", home: "https://relay.example.org:8443/", seq: 1 }, true)).toEqual({
      kind: "custom",
      host: "relay.example.org:8443",
    });
    expect(relayStatusLine({ kind: "custom_connecting", home: null, seq: 1 }, true)).toEqual({
      kind: "connecting",
    });
    expect(relayStatusLine({ kind: "fallback_connecting", home: null, seq: 1 }, true)).toEqual({
      kind: "fallback_connecting",
    });
    expect(
      relayStatusLine({ kind: "fallen_back", home: "https://default.example.org/", seq: 1 }, true),
    ).toEqual({ kind: "fallen_back" });
    expect(relayStatusLine({ kind: "default", home: null, seq: 1 }, true)).toEqual({ kind: "default" });
    expect(relayStatusLine({ kind: "off", home: null, seq: 1 }, true)).toEqual({ kind: "off" });
    expect(relayStatusLine({ kind: "off", home: null, seq: 1 }, false)).toEqual({ kind: "local_only" });
    expect(relayHost("https://relay.example.org/")).toBe("relay.example.org");
  });
});

describe("latestRelayStatus", () => {
  it("keeps the status with the highest seq, whichever arrives last", () => {
    const connecting = { kind: "custom_connecting", home: null, seq: 7 } as const;
    const connected = { kind: "custom", home: "https://relay.example.org/", seq: 8 } as const;
    expect(latestRelayStatus(null, connecting)).toBe(connecting);
    // The event for the newer status came before a save's older answer.
    expect(latestRelayStatus(connected, connecting)).toBe(connected);
    expect(latestRelayStatus(connecting, connected)).toBe(connected);
    expect(latestRelayStatus(connected, { ...connected })).toBe(connected);
  });
});

describe("relayDraftChanges", () => {
  const OTHER = "https://other.example.org/";

  it("is false for the settings as they are, however the URLs are spelled", () => {
    expect(relayDraftChanges(toRelayDraft(SETTINGS), SETTINGS)).toBe(false);
    const respelled = toRelayDraft({ ...SETTINGS, urls: [" https://RELAY.example.org:443 "] });
    expect(relayDraftChanges(respelled, SETTINGS)).toBe(false);
    const defaults: RelaySettings = { ...SETTINGS, choice: "default", urls: [] };
    expect(relayDraftChanges(toRelayDraft(defaults), defaults)).toBe(false);
  });

  it("is true for another choice, other relays or the same relays in another order", () => {
    const defaults: RelaySettings = { ...SETTINGS, choice: "default", urls: [] };
    expect(relayDraftChanges(toRelayDraft(defaults), SETTINGS)).toBe(true);
    expect(relayDraftChanges(toRelayDraft(SETTINGS), defaults)).toBe(true);
    expect(relayDraftChanges(toRelayDraft({ ...SETTINGS, urls: [OTHER] }), SETTINGS)).toBe(true);
    const two: RelaySettings = { ...SETTINGS, urls: [SETTINGS.urls[0]!, OTHER] };
    expect(relayDraftChanges(toRelayDraft(two), SETTINGS)).toBe(true);
    const reversed: RelaySettings = { ...SETTINGS, urls: [OTHER, SETTINGS.urls[0]!] };
    expect(relayDraftChanges(toRelayDraft(reversed), two)).toBe(true);
  });

  it("is false for a draft that breaks the rules: it is never sent", () => {
    const draft = relayDraftReducer(toRelayDraft(SETTINGS), { type: "add" });
    expect(relayDraftChanges(draft, SETTINGS)).toBe(false);
  });
});

describe("relayDraftDirty", () => {
  const defaults: RelaySettings = { ...SETTINGS, choice: "default", urls: [] };

  it("is false for the settings as they are, however the URLs are spelled", () => {
    expect(relayDraftDirty(toRelayDraft(SETTINGS), SETTINGS)).toBe(false);
    const respelled = toRelayDraft({ ...SETTINGS, urls: [" https://RELAY.example.org:443 "] });
    expect(relayDraftDirty(respelled, SETTINGS)).toBe(false);
    expect(relayDraftDirty(toRelayDraft(defaults), defaults)).toBe(false);
  });

  it("is true for another choice, and for a draft that breaks the rules (Save says why)", () => {
    expect(relayDraftDirty(toRelayDraft(SETTINGS), defaults)).toBe(true);
    const blank = relayDraftReducer(toRelayDraft(SETTINGS), { type: "add" });
    expect(relayDraftDirty(blank, SETTINGS)).toBe(true);
  });
});

describe("relayDraftDropsCustom", () => {
  it("is true only when the default relays replace saved custom ones", () => {
    const defaults: RelaySettings = { ...SETTINGS, choice: "default", urls: [] };
    const toDefault = relayDraftReducer(toRelayDraft(SETTINGS), {
      type: "choose",
      choice: "default",
    });
    expect(relayDraftDropsCustom(toDefault, SETTINGS)).toBe(true);
    expect(relayDraftDropsCustom(toRelayDraft(SETTINGS), SETTINGS)).toBe(false);
    expect(relayDraftDropsCustom(toRelayDraft(defaults), defaults)).toBe(false);
  });
});

describe("relayStatusTone", () => {
  it("marks relays in use, on their way, standing in and none", () => {
    expect(relayStatusTone({ kind: "default" })).toBe("positive");
    expect(relayStatusTone({ kind: "custom", host: "relay.example.org" })).toBe("positive");
    expect(relayStatusTone({ kind: "connecting" })).toBe("busy");
    expect(relayStatusTone({ kind: "fallen_back" })).toBe("warning");
    expect(relayStatusTone({ kind: "off" })).toBe("neutral");
  });
});

describe("applyRelayDraft", () => {
  it("never sends a draft that breaks the rules", async () => {
    const apply = vi.fn<(input: RelaySettingInput) => Promise<RelaySettings>>();
    const draft = toRelayDraft(SETTINGS);
    const broken = {
      ...draft,
      fields: [draft.fields[0]!, { id: 5, text: "http://relay.example.net", revision: 0, test: { kind: "idle" as const } }],
    };
    await expect(applyRelayDraft(broken, apply)).resolves.toEqual({
      kind: "rejected",
      error: { kind: "field", entry: 1, error: "scheme" },
    });
    expect(apply).not.toHaveBeenCalled();
  });

  it("sends the canonical URLs, or the default choice alone", async () => {
    const apply = vi.fn<(input: RelaySettingInput) => Promise<RelaySettings>>();
    apply.mockResolvedValue(SETTINGS);
    const draft = toRelayDraft({ ...SETTINGS, urls: [" https://Relay.example.org "] });
    await expect(applyRelayDraft(draft, apply)).resolves.toEqual({
      kind: "applied",
      settings: SETTINGS,
    });
    expect(apply).toHaveBeenLastCalledWith({
      choice: "custom",
      urls: ["https://relay.example.org/"],
    });
    await applyRelayDraft({ ...draft, choice: "default" }, apply);
    expect(apply).toHaveBeenLastCalledWith({ choice: "default" });
  });

  it("places a backend refusal at its field, the list or the section", async () => {
    const draft = toRelayDraft(SETTINGS);
    const refusing = (rejection: unknown) => () => Promise.reject(rejection);
    await expect(
      applyRelayDraft(draft, refusing({ code: "relay_url_too_long", entry: 0 })),
    ).resolves.toEqual({ kind: "rejected", error: { kind: "field", entry: 0, error: "too_long" } });
    expect(relayApplyError({ code: "relay_urls_too_many" })).toEqual({
      kind: "list",
      error: "too_many",
    });
    expect(relayApplyError({ code: "relay_settings_unavailable" })).toEqual({
      kind: "refused",
      code: "relay_settings_unavailable",
    });
    expect(relayApplyError({ code: "relay_unreachable", entry: 1 })).toEqual({
      kind: "unreachable",
      entry: 1,
    });
    // A field code without its entry has no field to go to.
    expect(relayApplyError({ code: "relay_url_invalid" })).toEqual({
      kind: "refused",
      code: "relay_url_invalid",
    });
  });
});
