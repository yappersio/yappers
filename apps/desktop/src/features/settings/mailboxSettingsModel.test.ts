import { describe, expect, it, vi } from "vitest";

import type { MailboxSettings } from "../../bridge/mailboxSettingsBridge";
import {
  applyMailboxDraft,
  IDLE_ROUTE_TEST,
  mailboxDraftDirty,
  MAX_MAILBOX_ROUTE_BYTES,
  parseMailboxRouteText,
  routeTestFor,
  testMailboxRouteText,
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

describe("mailboxDraftDirty", () => {
  it("is dirty for another choice or another route, not for the saved one", () => {
    const saved = toMailboxDraft(SETTINGS);
    expect(mailboxDraftDirty(saved, SETTINGS)).toBe(false);
    expect(mailboxDraftDirty({ ...saved, customText: `
${saved.customText}
` }, SETTINGS)).toBe(
      false,
    );
    expect(mailboxDraftDirty({ ...saved, customText: "{}" }, SETTINGS)).toBe(true);
    expect(mailboxDraftDirty({ ...saved, choice: "this_device" }, SETTINGS)).toBe(true);
    // Another choice's route text is not what it applies.
    const operator = { ...SETTINGS, choice: "operator" as const };
    expect(mailboxDraftDirty({ choice: "operator", customText: "{}" }, operator)).toBe(false);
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

  it.each(["mailbox_rotation_in_grace", "mailbox_unreachable", "mailbox_not_a_mailbox"])(
    "reports the typed refusal %s by its stable code",
    async (code) => {
      const apply = vi.fn().mockRejectedValue({ code });
      await expect(
        applyMailboxDraft({ choice: "custom", customText: JSON.stringify(ROUTE) }, apply),
      ).resolves.toEqual({ kind: "refused", code });
    },
  );
});

describe("testMailboxRouteText", () => {
  const TEXT = JSON.stringify(ROUTE);

  it("tests the pasted route and reads the answer", async () => {
    const test = vi.fn().mockResolvedValue({ ok: true, connectMs: 312, error: null });
    await expect(testMailboxRouteText(TEXT, test)).resolves.toEqual({
      kind: "connected",
      text: TEXT,
      connectMs: 312,
    });
    expect(test).toHaveBeenCalledWith(ROUTE);
  });

  it.each(["invalid_route", "unreachable", "not_a_mailbox", "unavailable"] as const)(
    "reads a %s answer",
    async (error) => {
      const test = vi.fn().mockResolvedValue({ ok: false, connectMs: null, error });
      await expect(testMailboxRouteText(TEXT, test)).resolves.toEqual({
        kind: "failed",
        text: TEXT,
        error,
      });
    },
  );

  it("never sends a malformed route", async () => {
    const test = vi.fn();
    await expect(testMailboxRouteText('{"endpoint_id":"short"}', test)).resolves.toEqual({
      kind: "refused",
      text: '{"endpoint_id":"short"}',
      error: "shape",
    });
    await expect(testMailboxRouteText("", test)).resolves.toEqual({
      kind: "refused",
      text: "",
      error: "empty",
    });
    expect(test).not.toHaveBeenCalled();
  });

  it("reads a test that cannot run as unavailable", async () => {
    const test = vi.fn().mockRejectedValue(new Error("no backend"));
    await expect(testMailboxRouteText(TEXT, test)).resolves.toEqual({
      kind: "failed",
      text: TEXT,
      error: "unavailable",
      code: "backend_unavailable",
    });
  });
});

describe("routeTestFor", () => {
  it("shows a test only beside the text it ran on", () => {
    const connected = { kind: "connected", text: "a", connectMs: 5 } as const;
    expect(routeTestFor(connected, "a")).toBe(connected);
    expect(routeTestFor(connected, "ab")).toBe(IDLE_ROUTE_TEST);
    const testing = { kind: "testing", text: "a" } as const;
    expect(routeTestFor(testing, "a")).toBe(testing);
    expect(routeTestFor(testing, "")).toBe(IDLE_ROUTE_TEST);
    expect(routeTestFor(IDLE_ROUTE_TEST, "a")).toBe(IDLE_ROUTE_TEST);
  });
});
