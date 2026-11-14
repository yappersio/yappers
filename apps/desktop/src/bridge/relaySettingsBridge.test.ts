import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  getRelaySettings,
  listenForRelayStatus,
  RELAY_STATUS_CHANGED_EVENT,
  relaySettingsRefusal,
  setRelaySettings,
  testRelay,
} from "./relaySettingsBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

const RELAY = "https://relay.example.org/";

function settings(overrides: Record<string, unknown> = {}) {
  return {
    choice: "default",
    urls: [],
    pkarr: null,
    status: { kind: "default", home: null, seq: 1 },
    applies: true,
    ...overrides,
  };
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
});

describe("getRelaySettings", () => {
  it("reads the default relays", async () => {
    vi.mocked(invoke).mockResolvedValue(settings());
    await expect(getRelaySettings()).resolves.toEqual(settings());
    expect(invoke).toHaveBeenCalledWith("relay_settings");
  });

  it("reads custom relays with the home relay in use and the local-only network", async () => {
    const custom = settings({
      choice: "custom",
      urls: [RELAY, "https://second.example.org/"],
      status: { kind: "custom", home: RELAY, seq: 1 },
    });
    vi.mocked(invoke).mockResolvedValue(custom);
    await expect(getRelaySettings()).resolves.toEqual(custom);
    const local = settings({ status: { kind: "off", home: null, seq: 1 }, applies: false });
    vi.mocked(invoke).mockResolvedValue(local);
    await expect(getRelaySettings()).resolves.toEqual(local);
  });

  it.each([
    ["an unknown choice", { choice: "own" }],
    ["urls beside the default choice", { urls: [RELAY] }],
    ["a custom choice without urls", { choice: "custom" }],
    [
      "four custom urls",
      { choice: "custom", urls: [RELAY, "https://b.example.org/", "https://c.example.org/", "https://d.example.org/"] },
    ],
    ["an empty url", { choice: "custom", urls: [""] }],
    ["an unknown status", { status: { kind: "relayed", home: null, seq: 1 } }],
    ["a custom status without its home", { status: { kind: "custom", home: null, seq: 1 } }],
    ["a home beside the default status", { status: { kind: "default", home: RELAY, seq: 1 } }],
    ["a status with an extra key", { status: { kind: "off", home: null, seq: 1, since: 1 } }],
    ["a status without its seq", { status: { kind: "off", home: null } }],
    ["a negative seq", { status: { kind: "off", home: null, seq: -1 } }],
    ["a non-boolean applies", { applies: "yes" }],
    ["an extra key", { extra: true }],
  ])("rejects %s", async (_, overrides) => {
    vi.mocked(invoke).mockResolvedValue(settings(overrides));
    await expect(getRelaySettings()).rejects.toThrow();
  });
});

describe("setRelaySettings", () => {
  it("sends the default choice alone", async () => {
    vi.mocked(invoke).mockResolvedValue(settings());
    await setRelaySettings({ choice: "default" });
    expect(invoke).toHaveBeenCalledWith("set_relay_settings", { settings: { choice: "default" } });
  });

  it("sends custom relays as given and nothing else", async () => {
    const answer = settings({
      choice: "custom",
      urls: [RELAY],
      status: { kind: "custom_connecting", home: null, seq: 1 },
    });
    vi.mocked(invoke).mockResolvedValue(answer);
    const input = { choice: "custom" as const, urls: [" https://Relay.example.org "], note: "x" };
    await expect(setRelaySettings(input)).resolves.toEqual(answer);
    expect(invoke).toHaveBeenCalledWith("set_relay_settings", {
      settings: { choice: "custom", urls: [" https://Relay.example.org "] },
    });
  });

  it("passes a typed refusal through untouched and reads its entry", async () => {
    const refusal = { code: "relay_url_scheme", entry: 1 };
    vi.mocked(invoke).mockRejectedValue(refusal);
    await expect(
      setRelaySettings({ choice: "custom", urls: [RELAY, "http://relay.example.org"] }),
    ).rejects.toEqual(refusal);
    expect(relaySettingsRefusal(refusal)).toEqual({ code: "relay_url_scheme", entry: 1 });
    expect(relaySettingsRefusal({ code: "relay_urls_empty" })).toEqual({
      code: "relay_urls_empty",
      entry: null,
    });
    expect(relaySettingsRefusal({ code: "relay_url_invalid", entry: -1 })).toEqual({
      code: "relay_url_invalid",
      entry: null,
    });
    expect(relaySettingsRefusal(new Error("gone"))).toEqual({
      code: "backend_unavailable",
      entry: null,
    });
  });
});

describe("testRelay", () => {
  it("reads an answer and each refusal", async () => {
    vi.mocked(invoke).mockResolvedValue({ ok: true, connectMs: 84, error: null });
    await expect(testRelay(RELAY)).resolves.toEqual({ ok: true, connectMs: 84, error: null });
    expect(invoke).toHaveBeenCalledWith("test_relay", { url: RELAY });
    for (const error of ["invalid_url", "unreachable", "unavailable", "private_address"]) {
      vi.mocked(invoke).mockResolvedValue({ ok: false, connectMs: null, error });
      await expect(testRelay(RELAY)).resolves.toEqual({ ok: false, connectMs: null, error });
    }
  });

  it.each([
    ["an answer without its connect time", { ok: true, connectMs: null, error: null }],
    ["an answer with an error", { ok: true, connectMs: 3, error: "unreachable" }],
    ["a refusal with a connect time", { ok: false, connectMs: 3, error: "unreachable" }],
    ["an unknown error", { ok: false, connectMs: null, error: "timeout" }],
    ["a negative connect time", { ok: true, connectMs: -1, error: null }],
    ["an extra key", { ok: true, connectMs: 3, error: null, host: "x" }],
  ])("rejects %s", async (_, answer) => {
    vi.mocked(invoke).mockResolvedValue(answer);
    await expect(testRelay(RELAY)).rejects.toThrow();
  });
});

describe("listenForRelayStatus", () => {
  it("hands on well-formed events and drops malformed ones", async () => {
    const unlisten = vi.fn();
    vi.mocked(listen).mockResolvedValue(unlisten);
    const onStatus = vi.fn();
    await expect(listenForRelayStatus(onStatus)).resolves.toBe(unlisten);
    const [[event, handler]] = vi.mocked(listen).mock.calls as unknown as [
      [string, (event: { payload: unknown }) => void],
    ];
    expect(event).toBe(RELAY_STATUS_CHANGED_EVENT);

    const fellBack = { status: { kind: "fallen_back", home: "https://default.example.org/", seq: 1 }, notice: "fell_back" };
    handler({ payload: fellBack });
    handler({ payload: { status: { kind: "custom_connecting", home: null, seq: 1 }, notice: null } });
    handler({ payload: { status: { kind: "custom", home: RELAY, seq: 1 }, notice: "noticed" } });
    handler({ payload: { status: { kind: "custom", home: null, seq: 1 }, notice: "recovered" } });
    handler({ payload: { status: { kind: "default", home: null, seq: 1 } } });
    expect(onStatus.mock.calls).toEqual([
      [fellBack],
      [{ status: { kind: "custom_connecting", home: null, seq: 1 }, notice: null }],
    ]);
  });
});
