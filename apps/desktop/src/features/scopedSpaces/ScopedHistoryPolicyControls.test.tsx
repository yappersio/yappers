import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { scopedSetHistoryPolicy } from "../../bridge/scopedHistoryBridge";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";

import {
  otherScopedHistoryPolicy,
  ScopedHistoryPolicyControls,
  setScopedHistoryPolicyAction,
} from "./ScopedHistoryPolicyControls";

vi.mock("../../bridge/scopedHistoryBridge", () => ({
  scopedHistoryPolicy: vi.fn(),
  scopedSetHistoryPolicy: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const OPERATION_ID = "b".repeat(64);
const NO_PERMISSIONS: readonly ScopedPermission[] = [];
const MANAGE_SPACE: readonly ScopedPermission[] = ["manage_space"];

beforeEach(() => {
  vi.mocked(scopedSetHistoryPolicy).mockReset();
});

describe("otherScopedHistoryPolicy", () => {
  it("toggles all_retained to from_grant and back", () => {
    expect(otherScopedHistoryPolicy("all_retained")).toBe("from_grant");
    expect(otherScopedHistoryPolicy("from_grant")).toBe("all_retained");
  });
});

// The component's own toggle handler delegates straight to this action (it
// computes "the other policy" via `otherScopedHistoryPolicy` and hands it
// here) -- see this file's own top-of-module note on why mount-effect and
// click-driven re-renders themselves are not exercised by this suite.
describe("setScopedHistoryPolicyAction", () => {
  it("calls the bridge with the given policy and reports success", async () => {
    vi.mocked(scopedSetHistoryPolicy).mockResolvedValue({ operationId: OPERATION_ID });
    const result = await setScopedHistoryPolicyAction(SPACE_ID, "from_grant");
    expect(scopedSetHistoryPolicy).toHaveBeenCalledWith(SPACE_ID, "from_grant");
    expect(result).toEqual({ ok: true });
  });

  it("surfaces the bridge's own typed refusal", async () => {
    vi.mocked(scopedSetHistoryPolicy).mockRejectedValue({ code: "scoped_rejected" });
    const result = await setScopedHistoryPolicyAction(SPACE_ID, "all_retained");
    expect(result).toEqual({ ok: false, errorCode: "scoped_rejected" });
  });
});

// `renderToStaticMarkup` runs no effect, so these only reach the state a
// mount holds before `scopedHistoryPolicy` resolves -- exactly the "unknown"
// state the switch and this component's own loading line describe, not
// the fetched policy itself. Combined with the two `describe` blocks above
// (the toggle direction and the bridge call + typed refusal the toggle
// handler delegates to), this covers what this project's vitest tier -- no
// jsdom, so no simulated `onChange`/effect -- can exercise directly; see
// this slice's coordinator report for the gap this leaves.
function render(isOwner: boolean, permissions: readonly ScopedPermission[]) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedHistoryPolicyControls spaceId={SPACE_ID} isOwner={isOwner} permissions={permissions} />
    </I18nProvider>,
  );
}

describe("ScopedHistoryPolicyControls", () => {
  it("renders nothing for an account that is neither the owner nor holds manage_space", () => {
    expect(render(false, NO_PERMISSIONS)).toBe("");
  });

  it("names its group and shows the loading state for the owner, before the read settles", () => {
    const html = render(true, NO_PERMISSIONS);
    expect(html).toContain('aria-label="Message history"');
    expect(html).toContain("Loading history setting");
    // The switch only appears once the mount fetch resolves, which never
    // happens in a single static render (no effect runs).
    expect(html).not.toContain("New members see earlier messages");
  });

  it("renders for a non-owner account holding manage_space", () => {
    expect(render(false, MANAGE_SPACE)).toContain("Message history");
  });
});
