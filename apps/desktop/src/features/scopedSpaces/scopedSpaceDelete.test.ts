import { afterEach, describe, expect, it, vi } from "vitest";

import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { typedTextMatches } from "../../shared/ui/overlay/confirmQueue";

import {
  ownsListedScopedSpace,
  scopedSpaceDeleteRequest,
  type ScopedSpaceDeleteGuard,
} from "./scopedSpaceDelete";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, type ScopedQueryStatus } from "./scopedSpaceQueryStore";
import { scopedRefreshVisible } from "./scopedRefreshPolicy";

const SPACE_ID = "a".repeat(64);
const copy = enCatalog.spaceManage;

function request(overrides: Partial<Parameters<typeof scopedSpaceDeleteRequest>[0]> = {}) {
  return scopedSpaceDeleteRequest({
    spaceId: SPACE_ID,
    name: "Tokyo Crew",
    copy,
    isCurrent: () => true,
    run: async () => ({ ok: true }),
    ...overrides,
  });
}

afterEach(() => {
  scopedSpaceQueryStore.getState().reset();
  vi.useRealTimers();
});

describe("scopedSpaceDeleteRequest", () => {
  it("names the Space, says it cannot be undone and waits for its exact name", () => {
    const built = request();
    expect(built.title).toBe("Delete Tokyo Crew?");
    expect(built.description).toContain("cannot be undone");
    expect(built.confirmLabel).toBe("Delete Space");
    expect(built.tone).toBe("danger");
    expect(built.typeToConfirm).toEqual({ expected: "Tokyo Crew", prompt: "Type Tokyo Crew to delete it." });
    // The confirmation compares case-sensitively, so a near miss keeps the button off.
    const expected = built.typeToConfirm?.expected ?? "";
    expect(typedTextMatches("Tokyo Crew", expected)).toBe(true);
    expect(typedTextMatches("tokyo crew", expected)).toBe(false);
    expect(typedTextMatches("Tokyo", expected)).toBe(false);
  });

  it("says the call ends with the Space when the owner is in its voice channel", () => {
    const plain = request();
    expect(plain.description).toBe(copy.deleteSpaceDetail);
    const inCall = request({ callLines: ["This ends your call in Lounge and stops your stream."] });
    expect(inCall.description).toBe(
      `${copy.deleteSpaceDetail} This ends your call in Lounge and stops your stream.`,
    );
    // It stays a typed-name question, whatever else it says.
    expect(inCall.typeToConfirm?.expected).toBe("Tokyo Crew");
  });

  it("closes itself, with a word for why, once the Space is no longer the reader's to delete", () => {
    let owned = true;
    const built = request({ isCurrent: () => owned });
    expect(built.target?.key).toBe(`delete-space:${SPACE_ID}`);
    expect(built.target?.isCurrent()).toBe(true);
    owned = false;
    expect(built.target?.isCurrent()).toBe(false);
    expect(built.target?.invalidatedMessage).toBe("This Space was deleted meanwhile.");
  });

  it("deletes the Space when confirmed, and carries a refusal back to the dialog", async () => {
    const run = vi.fn(async () => ({ ok: true }) as const);
    await expect(request({ run }).action?.(new AbortController().signal)).resolves.toEqual({ ok: true });
    expect(run).toHaveBeenCalledTimes(1);

    const refused = request({ run: async () => ({ ok: false, message: "No." }) });
    await expect(refused.action?.(new AbortController().signal)).resolves.toEqual({ ok: false, message: "No." });
  });

  describe("with a guard (the app password, once T30 lands)", () => {
    function guard(verify: ScopedSpaceDeleteGuard["verify"]): ScopedSpaceDeleteGuard {
      return { details: "password field", verify };
    }

    it("shows the guard's field in the dialog", () => {
      expect(request({ guard: guard(async () => ({ ok: true })) }).details).toBe("password field");
      expect(request().details).toBeUndefined();
    });

    it("checks the guard before deleting", async () => {
      const order: string[] = [];
      const built = request({
        guard: guard(async () => {
          order.push("verify");
          return { ok: true };
        }),
        run: async () => {
          order.push("delete");
          return { ok: true };
        },
      });
      await built.action?.(new AbortController().signal);
      expect(order).toEqual(["verify", "delete"]);
    });

    it("deletes nothing when the guard refuses, and shows why", async () => {
      const run = vi.fn(async () => ({ ok: true }) as const);
      const built = request({
        guard: guard(async () => ({ ok: false, message: "Wrong password." })),
        run,
      });
      await expect(built.action?.(new AbortController().signal)).resolves.toEqual({
        ok: false,
        message: "Wrong password.",
      });
      expect(run).not.toHaveBeenCalled();
    });
  });
});

describe("ownsListedScopedSpace", () => {
  function seed(spaces: Partial<ScopedSpaceSummary>[], status: ScopedQueryStatus = "ready") {
    scopedSpaceQueryStore.getState().replace(SCOPED_SPACE_LIST_KEY, {
      kind: "spaceList",
      status,
      requestGeneration: 1,
      errorCode: null,
      syncing: [],
      spaces: spaces.map((space) => ({
        spaceId: SPACE_ID,
        name: "Tokyo Crew",
        ownerAccountId: null,
        isOwner: false,
        isMember: true,
        permissions: [],
        isAdmin: false,
        channelCount: 0,
        avatar: null,
        archived: false,
        updateRequired: false,
        ...space,
      })),
    });
  }

  it("holds while the list has not settled, since it says nothing yet", () => {
    expect(ownsListedScopedSpace(SPACE_ID)).toBe(true);
    seed([], "refreshing");
    expect(ownsListedScopedSpace(SPACE_ID)).toBe(true);
  });

  it("holds while a settled list shows the Space as the reader's own", () => {
    seed([{ isOwner: true }]);
    expect(ownsListedScopedSpace(SPACE_ID)).toBe(true);
  });

  it("keeps the ownership guard undecided during a quiet refresh of the same cached list", () => {
    vi.useFakeTimers();
    seed([]);
    const cached = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
    scopedSpaceQueryStore.getState().replace(SCOPED_SPACE_LIST_KEY, {
      ...cached, status: "loading", requestGeneration: 2,
    });
    const pending = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
    expect(pending.kind === "spaceList" && cached.kind === "spaceList" && pending.spaces === cached.spaces)
      .toBe(true);
    expect(scopedRefreshVisible(pending)).toBe(false);
    expect(ownsListedScopedSpace(SPACE_ID)).toBe(true);
    scopedSpaceQueryStore.getState().replace(SCOPED_SPACE_LIST_KEY, {
      ...cached, status: "ready", requestGeneration: 2,
    });
    expect(ownsListedScopedSpace(SPACE_ID)).toBe(false);
  });

  it("fails once the settled list lacks the Space, or shows someone else as its owner", () => {
    seed([]);
    expect(ownsListedScopedSpace(SPACE_ID)).toBe(false);
    seed([{ isOwner: false }]);
    expect(ownsListedScopedSpace(SPACE_ID)).toBe(false);
  });
});
