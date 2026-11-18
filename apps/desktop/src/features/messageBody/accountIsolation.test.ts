import { afterEach, describe, expect, it, vi } from "vitest";

import { useSlot } from "../../test/scopedStorage";

const SLOT_A = "0123456789abcdef";
const SLOT_B = "fedcba9876543210";
const ACCOUNT = "a".repeat(64);

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("link policy storage per account", () => {
  it("does not show a site account A trusted to account B, even under the same account id", async () => {
    const local = useSlot(SLOT_A);
    vi.resetModules();
    const a = await import("./linkPolicyStore");
    a.linkPolicyStore.getState().trustHost(ACCOUNT, "example.com");
    expect(a.isTrustedHost(a.linkPolicyStore.getState().policy, ACCOUNT, "example.com")).toBe(true);

    useSlot(SLOT_B, local);
    vi.resetModules();
    const b = await import("./linkPolicyStore");
    expect(b.linkPolicyStore.getState().policy).toEqual(b.DEFAULT_LINK_POLICY);
  });
});
