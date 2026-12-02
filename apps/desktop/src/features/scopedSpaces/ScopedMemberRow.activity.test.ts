import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import type { MemberView } from "./memberSections";
import { memberStatus } from "./ScopedMemberRow";

function view(overrides: Partial<MemberView> = {}): MemberView {
  return {
    accountId: "peer",
    name: "Aiko",
    nameKind: "member",
    isLocal: false,
    isOwner: false,
    isAdmin: false,
    roles: [],
    look: { color: null, badge: null, badgeRoleName: null, hoistRoleId: null },
    presence: "online",
    lastSeenMs: null,
    path: "direct",
    rttMs: 20,
    activity: null,
    member: {} as MemberView["member"],
    ...overrides,
  };
}

const presenceOf = (() => ({ presence: null, chosenStatus: null })) as never;
const context = { hidingSelf: false, relationOf: () => "none" } as never;

describe("a member row's status line", () => {
  it("offers the shared activity for the row to show under the name", () => {
    const status = memberStatus(
      view({ activity: { kind: "playing", name: "Counter-Strike 2", startedAtMs: null } }),
      context,
      presenceOf,
      "en",
      enCatalog.spaceAdmin,
      1_800_000_000_000,
    );
    expect(status.status).toBe("Online");
    expect(status.activity).toEqual({
      kind: "playing",
      name: "Counter-Strike 2",
      startedAtMs: null,
    });
  });

  it("has no activity when the member is offline or shares none", () => {
    expect(memberStatus(view(), context, presenceOf, "en", enCatalog.spaceAdmin).activity)
      .toBeNull();
    expect(memberStatus(view({ presence: "offline" }), context, presenceOf, "en", enCatalog.spaceAdmin).activity)
      .toBeNull();
  });
});
