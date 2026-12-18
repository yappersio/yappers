import { describe, expect, it } from "vitest";

import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import {
  createScopedSpaceQueryStore,
  type ScopedSpaceQueryStore,
} from "../scopedSpaces/scopedSpaceQueryStore";
import { scopedMembersKey, scopedRolesKey } from "../scopedSpaces/scopedSpaceQueryRuntime";

import { MAX_REPORT_STAFF_CACHE_ENTRIES, reportStaffSelector } from "./useReportStaff";

const SPACE = "a".repeat(64);

function member(byte: string, over: Partial<ScopedSpaceMember> = {}): ScopedSpaceMember {
  return {
    accountId: byte.repeat(64),
    isOwner: false,
    isLocal: false,
    displayName: null,
    membershipOperationId: "e".repeat(64),
    isAdmin: false,
    roleIds: [],
    hasAvatar: false,
    photoHash: null,
    profileRevision: null,
    automated: false,
    ...over,
  };
}

function role(roleId: string, permissions: ScopedRoleSummary["permissions"]): ScopedRoleSummary {
  return { roleId, name: roleId, permissions, color: null, badge: null, hoist: false, memberCount: 1 };
}

function loaded(members: ScopedSpaceMember[], roles: ScopedRoleSummary[]): ScopedSpaceQueryStore {
  const store = createScopedSpaceQueryStore();
  store.getState().replace(scopedMembersKey(SPACE), {
    kind: "members", spaceId: SPACE, status: "ready", members, requestGeneration: 1, errorCode: null,
  });
  store.getState().replace(scopedRolesKey(SPACE), {
    kind: "roles", spaceId: SPACE, status: "ready", roles, offers: [], requestGeneration: 1, errorCode: null,
  });
  return store;
}

describe("the report staff set a message row reads (F1)", () => {
  it("keeps its object when a plain member joins, so no row re-renders for it", () => {
    const store = loaded([member("1", { isOwner: true })], []);
    const before = reportStaffSelector(store.getState(), SPACE);
    expect([...before]).toEqual(["1".repeat(64)]);

    store.getState().replace(scopedMembersKey(SPACE), {
      kind: "members", spaceId: SPACE, status: "ready",
      members: [member("1", { isOwner: true }), member("2")], requestGeneration: 2, errorCode: null,
    });
    expect(reportStaffSelector(store.getState(), SPACE)).toBe(before);
  });

  it("changes when a new Admin joins", () => {
    const store = loaded([member("1", { isOwner: true })], []);
    const before = reportStaffSelector(store.getState(), SPACE);
    store.getState().replace(scopedMembersKey(SPACE), {
      kind: "members", spaceId: SPACE, status: "ready",
      members: [member("1", { isOwner: true }), member("2", { isAdmin: true })], requestGeneration: 2, errorCode: null,
    });
    const after = reportStaffSelector(store.getState(), SPACE);
    expect(after).not.toBe(before);
    expect([...after].sort()).toEqual(["1".repeat(64), "2".repeat(64)]);
  });

  it("bounds the cached staff sets and drops the least recently used Space", () => {
    const store = loaded([member("1", { isOwner: true })], []);
    const before = reportStaffSelector(store.getState(), SPACE);
    for (let index = 0; index < MAX_REPORT_STAFF_CACHE_ENTRIES; index += 1) {
      reportStaffSelector(store.getState(), `other-${index}`);
    }
    // Fresh equivalent arrays miss the staff function's array-keyed WeakMap cache, so the
    // returned set can only match `before` when the Space's own LRU entry survived.
    store.getState().replace(scopedMembersKey(SPACE), {
      kind: "members", spaceId: SPACE, status: "ready",
      members: [member("1", { isOwner: true })], requestGeneration: 2, errorCode: null,
    });
    store.getState().replace(scopedRolesKey(SPACE), {
      kind: "roles", spaceId: SPACE, status: "ready",
      roles: [], offers: [], requestGeneration: 2, errorCode: null,
    });
    const after = reportStaffSelector(store.getState(), SPACE);
    expect(after).not.toBe(before);
    expect([...after]).toEqual(["1".repeat(64)]);
  });

  it("changes when a role starts or stops granting report moderation", () => {
    const store = loaded([member("1", { isOwner: true }), member("2", { roleIds: ["mod"] })], [role("mod", [])]);
    const before = reportStaffSelector(store.getState(), SPACE);
    expect([...before]).toEqual(["1".repeat(64)]);

    store.getState().replace(scopedRolesKey(SPACE), {
      kind: "roles", spaceId: SPACE, status: "ready",
      roles: [role("mod", ["delete_others_messages"])], offers: [], requestGeneration: 2, errorCode: null,
    });
    const after = reportStaffSelector(store.getState(), SPACE);
    expect([...after].sort()).toEqual(["1".repeat(64), "2".repeat(64)]);
  });
});
