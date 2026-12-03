import { describe, expect, it } from "vitest";

import {
  buildConversationRoute,
  buildWorkspaceRoute,
  buildMessagesClassicRoute,
  buildProductRoute,
  buildSpaceChannelRoute,
  buildSpaceRoute,
  buildSettingsRoute,
  openedFromSettings,
  parseBackedProductRoute,
  productLocationState,
  productSettingsSections,
  readProductLocationAccount,
  settingsLocationState,
  type BackedProductRoute,
} from "./routeDescriptors";

describe("settings sections", () => {
  it("lists every section the navigator shows, in its order (design-system 10.12.1)", () => {
    expect(productSettingsSections).toEqual([
      "profile",
      "accounts",
      "privacy",
      "activity",
      "appearance",
      "language",
      "chat",
      "voice",
      "stickers",
      "bots",
      "workspaces",
      "notifications",
      "mailbox",
      "contribution",
      "storage",
      "network",
      "devices",
      "diagnostics",
      "help",
      "about",
    ]);
    expect(buildSettingsRoute("diagnostics")).toBe("/settings/diagnostics");
    expect(buildSettingsRoute("mailbox")).toBe("/settings/mailbox");
  });
});

describe("product route descriptors", () => {
  it.each<BackedProductRoute>([
    { kind: "home" },
    { kind: "people" },
    { kind: "messages" },
    { kind: "workspaces" },
    { kind: "spaces" },
    { kind: "devices" },
    { kind: "activity" },
    { kind: "settings" },
  ])("round trips the $kind route", (descriptor) => {
    expect(parseBackedProductRoute(buildProductRoute(descriptor))).toEqual(
      descriptor,
    );
  });

  it("accepts a trailing slash without creating another route identity", () => {
    expect(parseBackedProductRoute("/people/")).toEqual({ kind: "people" });
  });

  it("builds an encoded conversation route without treating the parameter as authority", () => {
    expect(buildConversationRoute("peer/id")).toBe(
      "/messages/classic/peer%2Fid",
    );
    expect(buildMessagesClassicRoute(null)).toBe("/messages/classic");
    expect(buildWorkspaceRoute("workspace-a")).toBe(
      "/workspaces/workspace-a",
    );
    expect(parseBackedProductRoute("/messages/unknown")).toEqual({
      kind: "messages",
    });
  });

  it("builds settings sections without component string assembly", () => {
    expect(buildSettingsRoute(null)).toBe("/settings");
    expect(buildSettingsRoute("appearance")).toBe("/settings/appearance");
    // F20: Devices opens the device manager itself.
    expect(buildSettingsRoute("devices")).toBe("/devices");
  });

  it("tells a route Settings opened it, and only then", () => {
    expect(openedFromSettings(settingsLocationState("account-a"))).toBe(true);
    expect(openedFromSettings(productLocationState("account-a"))).toBe(false);
    expect(openedFromSettings(null)).toBe(false);
    expect(openedFromSettings({ accountId: "account-a", fromSettings: "yes" })).toBe(false);
  });

  it("builds encoded Space and channel candidates without granting authority", () => {
    expect(buildSpaceRoute("space/id")).toBe("/spaces/space%2Fid");
    expect(buildSpaceChannelRoute("space/id", "channel/id")).toBe(
      "/spaces/space%2Fid/channels/channel%2Fid",
    );
    expect(
      parseBackedProductRoute("/spaces/space/channels/channel"),
    ).toEqual({ kind: "spaces" });
  });

  it.each([
    "/",
    "/people/private-account",
    "/unknown",
  ])("keeps unsupported destination %s absent", (pathname) => {
    expect(parseBackedProductRoute(pathname)).toBeNull();
  });

  it("reads only typed account-bound location state", () => {
    expect(
      readProductLocationAccount(productLocationState("account-a")),
    ).toBe("account-a");
    expect(readProductLocationAccount(null)).toBeNull();
    expect(readProductLocationAccount({ accountId: 7 })).toBeNull();
    expect(readProductLocationAccount({ route: "/people" })).toBeNull();
  });
});
