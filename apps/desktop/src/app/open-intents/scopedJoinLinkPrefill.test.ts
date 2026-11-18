import type { useNavigate } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import { buildProductRoute, productLocationState } from "../router/routeDescriptors";
import {
  clearScopedJoinLinkPrefill,
  openScopedSpaceJoin,
  readScopedJoinLinkHistory,
  readScopedJoinLinkPrefill,
  setScopedJoinLinkPrefill,
} from "./scopedJoinLinkPrefill";

afterEach(() => clearScopedJoinLinkPrefill());

function navigateMock(): ReturnType<typeof useNavigate> {
  return vi.fn() as unknown as ReturnType<typeof useNavigate>;
}

// Mirrors friendRequestPrefill.test.ts's own coverage of the same shape
// (account-bound, memory-only, explicitly clearable) for this store's
// non-reactive read/write surface; `useScopedJoinLinkPrefill`'s reactive
// hook is exercised through the rail/dialog it drives, not here.
describe("ephemeral Space-join-link prefill", () => {
  it("is account-bound, memory-only, and explicitly clearable", () => {
    setScopedJoinLinkPrefill("account-a", "yapinvite1:fixture");
    expect(readScopedJoinLinkPrefill("account-a")).toBe("yapinvite1:fixture");
    expect(readScopedJoinLinkPrefill("account-b")).toBe("");
    clearScopedJoinLinkPrefill("account-a");
    expect(readScopedJoinLinkPrefill("account-a")).toBe("");
  });

  it("a later set for a different account replaces the pending one rather than merging with it", () => {
    setScopedJoinLinkPrefill("account-a", "yapinvite1:aaaa");
    setScopedJoinLinkPrefill("account-b", "yapjoin1:bbbb");
    expect(readScopedJoinLinkPrefill("account-a")).toBe("");
    expect(readScopedJoinLinkPrefill("account-b")).toBe("yapjoin1:bbbb");
  });

  it("clearing with no account id clears whatever is pending", () => {
    setScopedJoinLinkPrefill("account-a", "yapinvite1:fixture");
    clearScopedJoinLinkPrefill();
    expect(readScopedJoinLinkPrefill("account-a")).toBe("");
  });

  it("clearing for an account that does not own the pending value leaves it untouched", () => {
    setScopedJoinLinkPrefill("account-a", "yapinvite1:fixture");
    clearScopedJoinLinkPrefill("account-b");
    expect(readScopedJoinLinkPrefill("account-a")).toBe("yapinvite1:fixture");
  });

  it("carries the invitation card's history window with its link", () => {
    openScopedSpaceJoin("account-a", "yapinvite1:fixture", navigateMock(), "last_7_days");
    expect(readScopedJoinLinkHistory("account-a")).toBe("last_7_days");
    setScopedJoinLinkPrefill("account-b", "yapjoin1:plain");
    expect(readScopedJoinLinkHistory("account-b")).toBeNull();
    expect(readScopedJoinLinkHistory("account-a")).toBeNull();
  });
});

// MVP plan section 2.4: both the deep-link dispatcher and the DM Join card
// open the join screen through this one path, and it must only ever
// prefill and navigate -- redemption is the user's own Join action inside
// the dialog, never this call.
describe("openScopedSpaceJoin", () => {
  it("prefills the link for the account and navigates to the Spaces route", () => {
    const navigate = navigateMock();
    openScopedSpaceJoin("account-a", "yapinvite1:fixture", navigate);
    expect(readScopedJoinLinkPrefill("account-a")).toBe("yapinvite1:fixture");
    expect(navigate).toHaveBeenCalledWith(
      buildProductRoute({ kind: "spaces" }),
      { state: productLocationState("account-a") },
    );
    expect(navigate).toHaveBeenCalledTimes(1);
  });

  it("a second call for the same account replaces the pending link with the new one", () => {
    const navigate = navigateMock();
    openScopedSpaceJoin("account-a", "yapinvite1:first", navigate);
    openScopedSpaceJoin("account-a", "yapjoin1:second", navigate);
    expect(readScopedJoinLinkPrefill("account-a")).toBe("yapjoin1:second");
    expect(navigate).toHaveBeenCalledTimes(2);
  });
});
