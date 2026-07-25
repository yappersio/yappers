import { describe, expect, it } from "vitest";

import {
  buildConversationRoute,
  buildMessagesCanvasRoute,
  buildMessagesClassicRoute,
  buildProductRoute,
  buildSettingsRoute,
  parseBackedProductRoute,
  productLocationState,
  readProductLocationAccount,
  type BackedProductRoute,
} from "./routeDescriptors";

describe("product route descriptors", () => {
  it.each<BackedProductRoute>([
    { kind: "home" },
    { kind: "people" },
    { kind: "messages" },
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
    expect(buildMessagesCanvasRoute("canvas-a")).toBe(
      "/messages/canvases/canvas-a",
    );
    expect(parseBackedProductRoute("/messages/unknown")).toEqual({
      kind: "messages",
    });
  });

  it("builds settings sections without component string assembly", () => {
    expect(buildSettingsRoute(null)).toBe("/settings");
    expect(buildSettingsRoute("appearance")).toBe("/settings/appearance");
  });

  it.each([
    "/",
    "/spaces/private",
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
