import { describe, expect, it, vi } from "vitest";

import type { MailboxSettings } from "../../bridge/mailboxSettingsBridge";
import {
  applyMailboxDraft,
  MAX_MAILBOX_ROUTE_BYTES,
  parseMailboxRouteText,
  toMailboxDraft,
} from "./mailboxSettingsModel";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const ENDPOINT_ID = "c".repeat(64);

const ROUTE = {
  endpoint_id: ENDPOINT_ID,
  direct_addresses: ["203.0.113.7:4433"],
  relay_urls: ["https://relay.example.com/"],
};

const SETTINGS: MailboxSettings = {
  choice: "custom",
  customRoute: ROUTE,
  operatorAvailable: true,
  effective: "custom",
  effectiveEndpointId: ENDPOINT_ID,
  fallbackReason: null,
  graceEndsAtMs: null,
};

describe("parseMailboxRouteText", () => {
  it("reads a route file as the mailbox's operator gives it", () => {
    expect(parseMailboxRouteText(JSON.stringify(ROUTE, null, 2))).toEqual({
      ok: true,
      route: ROUTE,
    });
  });

  it("defaults missing hint lists to empty, as the backend reads a route file", () => {
    expect(parseMailboxRouteText(`  {"endpoint_id":"${ENDPOINT_ID}"}  `)).toEqual({
      ok: true,
      route: { endpoint_id: ENDPOINT_ID, direct_addresses: [], relay_urls: [] },
    });
  });

  it.each([
    ["", "empty"],
    ["   ", "empty"],
    ["{ endpoint_id: nope", "not_json"],
    ["[]", "shape"],
    ['"a route"', "shape"],
    ['{"endpoint_id":"short"}', "shape"],
    [`{"endpoint_id":"${ENDPOINT_ID.toUpperCase()}"}`, "shape"],
    [`{"endpoint_id":"${ENDPOINT_ID}","relay_urls":"https://relay.example.com/"}`, "shape"],
    [`{"endpoint_id":"${ENDPOINT_ID}","direct_addresses":[4433]}`, "shape"],
    [`{"endpoint_id":"${ENDPOINT_ID}","inbox":"unexpected"}`, "shape"],
  ])("refuses %j as %s", (text, error) => {
    expect(parseMailboxRouteText(text)).toEqual({ ok: false, error });
  });

  it("refuses a route larger than the backend reads", () => {
    const padded = `{"endpoint_id":"${ENDPOINT_ID}","relay_urls":["${"r".repeat(MAX_MAILBOX_ROUTE_BYTES)}"]}`;
    expect(parseMailboxRouteText(padded)).toEqual({ ok: false, error: "too_large" });
  });
});

describe("toMailboxDraft", () => {
  it("shows a custom route as pretty JSON and no text otherwise", () => {
    expect(toMailboxDraft(SETTINGS)).toEqual({
      choice: "custom",
      customText: JSON.stringify(ROUTE, null, 2),
    });
    expect(
      toMailboxDraft({ ...SETTINGS, choice: "operator", customRoute: null }),
    ).toEqual({ choice: "operator", customText: "" });
  });
});

describe("applyMailboxDraft", () => {
  it("applies a choice and hands back the settings the backend answers", async () => {
    const apply = vi.fn().mockResolvedValue({ ...SETTINGS, choice: "this_device" });
    await expect(
      applyMailboxDraft({ choice: "this_device", customText: "ignored" }, apply),
    ).resolves.toEqual({
      kind: "applied",
      settings: { ...SETTINGS, choice: "this_device" },
    });
    expect(apply).toHaveBeenCalledWith({ choice: "this_device" });
  });

  it("sends a pasted custom route in the route file's shape", async () => {
    const apply = vi.fn().mockResolvedValue(SETTINGS);
    await applyMailboxDraft({ choice: "custom", customText: JSON.stringify(ROUTE) }, apply);
    expect(apply).toHaveBeenCalledWith({ choice: "custom", route: ROUTE });
  });

  it("never sends a malformed custom route", async () => {
    const apply = vi.fn();
    await expect(
      applyMailboxDraft({ choice: "custom", customText: '{"endpoint_id":"short"}' }, apply),
    ).resolves.toEqual({ kind: "invalid", error: "shape" });
    await expect(applyMailboxDraft({ choice: "custom", customText: "" }, apply)).resolves.toEqual(
      { kind: "invalid", error: "empty" },
    );
    expect(apply).not.toHaveBeenCalled();
  });

  it("reports a typed refusal by its stable code", async () => {
    const apply = vi.fn().mockRejectedValue({ code: "mailbox_rotation_in_grace" });
    await expect(
      applyMailboxDraft({ choice: "custom", customText: JSON.stringify(ROUTE) }, apply),
    ).resolves.toEqual({ kind: "refused", code: "mailbox_rotation_in_grace" });
  });
});
