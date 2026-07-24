import { describe, expect, it } from "vitest";

import { retainsAccountSecret } from "./secretLifecycle";

describe("secret lifecycle", () => {
  it("retains a value only inside its owning account lifecycle", () => {
    expect(retainsAccountSecret("account-a", "account-a")).toBe(true);
    expect(retainsAccountSecret("account-a", "account-b")).toBe(false);
    expect(retainsAccountSecret("account-a", null)).toBe(false);
    expect(retainsAccountSecret(null, "account-a")).toBe(false);
  });
});
