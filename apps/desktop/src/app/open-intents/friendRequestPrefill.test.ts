import { afterEach, describe, expect, it } from "vitest";

import {
  clearFriendRequestPrefill,
  readFriendRequestPrefill,
  setFriendRequestPrefill,
} from "./friendRequestPrefill";

afterEach(() => clearFriendRequestPrefill());

describe("ephemeral friend-code prefill", () => {
  it("is account-bound, memory-only, and explicitly clearable", () => {
    setFriendRequestPrefill("account-a", "hub1-secret-fixture");
    expect(readFriendRequestPrefill("account-a")).toBe(
      "hub1-secret-fixture",
    );
    expect(readFriendRequestPrefill("account-b")).toBe("");
    clearFriendRequestPrefill("account-a");
    expect(readFriendRequestPrefill("account-a")).toBe("");
  });
});
