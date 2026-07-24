import { describe, expect, it } from "vitest";

import {
  buildProductRoute,
  parseBackedProductRoute,
  productLocationState,
  readProductLocationAccount,
  type BackedProductRoute,
} from "./routeDescriptors";

describe("product route descriptors", () => {
  it.each<BackedProductRoute>([
    { kind: "home" },
    { kind: "people" },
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

  it.each([
    "/",
    "/messages",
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
