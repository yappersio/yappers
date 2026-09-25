import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  getMailboxSettings,
  parseMailboxRoute,
  setMailboxSettings,
  type MailboxRoute,
} from "./mailboxSettingsBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const ENDPOINT_ID = "a".repeat(64);
const OTHER_ENDPOINT_ID = "b".repeat(64);

const ROUTE: MailboxRoute = {
  endpoint_id: ENDPOINT_ID,
  direct_addresses: ["203.0.113.7:4433"],
  relay_urls: ["https://relay.example.com/"],
};

function settings(overrides: Record<string, unknown> = {}) {
  return {
    choice: "operator",
    customRoute: null,
    operatorAvailable: true,
    effective: "operator",
    effectiveEndpointId: OTHER_ENDPOINT_ID,
    fallbackReason: null,
    graceEndsAtMs: null,
    ...overrides,
  };
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("getMailboxSettings", () => {
  it("reads the operator default", async () => {
    vi.mocked(invoke).mockResolvedValue(settings());
    await expect(getMailboxSettings()).resolves.toEqual(settings());
    expect(invoke).toHaveBeenCalledWith("mailbox_settings");
  });

  it("reads a custom choice with its route, a fallback and a grace end", async () => {
    const value = settings({
      choice: "custom",
      customRoute: ROUTE,
      effective: "other",
      fallbackReason: "rotation_in_grace",
      graceEndsAtMs: 1_800_000_000_000,
    });
    vi.mocked(invoke).mockResolvedValue(value);
    await expect(getMailboxSettings()).resolves.toEqual(value);
  });

  it("reads settings that know no mailbox yet", async () => {
    const value = settings({
      choice: "this_device",
      effective: null,
      effectiveEndpointId: null,
      operatorAvailable: false,
    });
    vi.mocked(invoke).mockResolvedValue(value);
    await expect(getMailboxSettings()).resolves.toEqual(value);
  });

  it.each([
    ["an unknown choice", { choice: "elsewhere" }],
    ["an unknown effective kind", { effective: "hosted" }],
    ["an unknown fallback reason", { fallbackReason: "offline" }],
    ["an uppercase endpoint id", { effectiveEndpointId: "A".repeat(64) }],
    ["an effective kind without its endpoint", { effectiveEndpointId: null }],
    ["a custom choice without its route", { choice: "custom" }],
    ["a route beside another choice", { customRoute: ROUTE }],
    ["a negative grace end", { graceEndsAtMs: -1 }],
    ["an extra key", { extra: true }],
  ])("rejects %s", async (_, overrides) => {
    vi.mocked(invoke).mockResolvedValue(settings(overrides));
    await expect(getMailboxSettings()).rejects.toThrow();
  });

  it("rejects a custom route with an extra key", async () => {
    vi.mocked(invoke).mockResolvedValue(
      settings({ choice: "custom", customRoute: { ...ROUTE, inbox: "x" } }),
    );
    await expect(getMailboxSettings()).rejects.toThrow();
  });
});

describe("setMailboxSettings", () => {
  it.each(["operator", "this_device"] as const)("sends the %s choice alone", async (choice) => {
    vi.mocked(invoke).mockResolvedValue(settings({ choice }));
    await setMailboxSettings({ choice });
    expect(invoke).toHaveBeenCalledWith("set_mailbox_settings", { settings: { choice } });
  });

  it("sends a custom route in the route file's own shape, and nothing else", async () => {
    vi.mocked(invoke).mockResolvedValue(settings({ choice: "custom", customRoute: ROUTE }));
    const route = { ...ROUTE, note: "not the route file's" } as MailboxRoute;
    await expect(
      setMailboxSettings({ choice: "custom", route: { ...ROUTE } }),
    ).resolves.toMatchObject({ choice: "custom", customRoute: ROUTE });
    expect(invoke).toHaveBeenCalledWith("set_mailbox_settings", {
      settings: { choice: "custom", route: ROUTE },
    });
    vi.mocked(invoke).mockClear();
    await expect(setMailboxSettings({ choice: "custom", route })).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("pre-validates the custom route before invoking", async () => {
    await expect(
      setMailboxSettings({
        choice: "custom",
        route: { ...ROUTE, endpoint_id: "short" },
      }),
    ).rejects.toThrow("route endpoint_id is invalid");
    await expect(
      setMailboxSettings({
        choice: "custom",
        route: { ...ROUTE, relay_urls: [""] },
      }),
    ).rejects.toThrow("route relay_urls is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("passes a typed refusal through untouched", async () => {
    vi.mocked(invoke).mockRejectedValue({ code: "mailbox_rotation_in_grace" });
    await expect(setMailboxSettings({ choice: "this_device" })).rejects.toEqual({
      code: "mailbox_rotation_in_grace",
    });
  });
});

describe("parseMailboxRoute", () => {
  it("accepts a route with empty hint lists", () => {
    const route = { endpoint_id: ENDPOINT_ID, direct_addresses: [], relay_urls: [] };
    expect(parseMailboxRoute(route, "route")).toEqual(route);
  });

  it("requires every key", () => {
    expect(() =>
      parseMailboxRoute({ endpoint_id: ENDPOINT_ID, relay_urls: [] }, "route"),
    ).toThrow("route shape is invalid");
  });
});
