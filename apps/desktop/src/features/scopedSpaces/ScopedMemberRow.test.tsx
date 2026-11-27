import { describe, expect, it, vi } from "vitest";

import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { SCOPED_PERMISSIONS } from "../../bridge/scopedValidation";
import { enCatalog } from "../../i18n/catalogs/en";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import type { HubMenuEntry } from "../../shared/ui/primitive/HubMenu";

import { opensContextMenu } from "./ScopedMemberRow";
import { memberMenuItems, type MemberRowContext } from "./memberRowActions";
import { memberRelationActions, type MemberRelation } from "./memberRelation";
import { memberViews } from "./memberSections";

const SPACE_ID = "a".repeat(64);
const LOCAL = "c".repeat(64);
const MERT = "d".repeat(64);
const TEXT = enCatalog;

const MERT_MEMBER: ScopedSpaceMember = {
  accountId: MERT,
  isOwner: false,
  isLocal: false,
  displayName: "Mert",
  membershipOperationId: "e".repeat(64),
  isAdmin: false,
  roleIds: [],
  hasAvatar: false,
  photoHash: null,
  profileRevision: null,
  automated: false,
};

const [MERT_VIEW] = memberViews(
  [MERT_MEMBER],
  null,
  {
    localAccountId: LOCAL,
    localName: null,
    youLabel: "You",
    contacts: [],
    memberNames: new Map([[MERT, "Mert"]]),
  },
  [],
);

const REGULAR: readonly ScopedPermission[] = ["send_message", "view_channel"];

function context(
  isOwner: boolean,
  onTransfer = vi.fn(),
  relation: MemberRelation = null,
  onRelation = vi.fn(),
  sending: ReadonlySet<string> = new Set(),
): MemberRowContext {
  return {
    spaceId: SPACE_ID,
    standing: { isOwner, permissions: isOwner ? SCOPED_PERMISSIONS : REGULAR },
    moderation: isOwner
      ? { canKick: true, canBan: true, canUnban: true, canLeave: true, canPurge: false, canPrune: false, canSetNewMemberWait: false, newMemberWaitMinutes: 0, canTimeOut: false, canSetJoinGuard: false, lockdown: false, joinMaxJoins: 0, joinPerMinutes: 0, timedOut: [] }
      : { canKick: false, canBan: false, canUnban: false, canLeave: true, canPurge: false, canPrune: false, canSetNewMemberWait: false, newMemberWaitMinutes: 0, canTimeOut: false, canSetJoinGuard: false, lockdown: false, joinMaxJoins: 0, joinPerMinutes: 0, timedOut: [] },
    rolesEntry: null,
    held: SCOPED_PERMISSIONS,
    hidingSelf: false,
    register: () => {},
    onModerate: () => {},
    onTransfer,
    relationOf: () => relation,
    onRelation,
    sendingFriendRequests: sending,
  };
}

function labels(items: readonly HubMenuEntry[]): string[] {
  return items.map((item) => ("label" in item ? (item.label ?? "") : "---"));
}

describe("a member row's menu (More and the context menu)", () => {
  it("lets every reader view all held roles, including owner, Admin and its own roles", async () => {
    if (MERT_VIEW === undefined) throw new Error("no view");
    const role = {
      roleId: "f".repeat(64), name: "Helpers", permissions: ["kick" as const],
      color: null, badge: null, hoist: false, memberCount: 1,
    };
    const onViewRoles = vi.fn();
    for (const flags of [{ isOwner: true }, { isAdmin: true }, { isLocal: true }]) {
      const view = { ...MERT_VIEW, member: { ...MERT_MEMBER, ...flags }, roles: [role] };
      const item = memberMenuItems(view, context(false), TEXT, onViewRoles).find(
        (entry) => entry.id === "viewRoles",
      );
      expect(item).toMatchObject({ label: TEXT.scopedSpaces.memberRolesLabel(view.name) });
      if (item !== undefined && "onSelect" in item) await item.onSelect?.();
    }
    expect(onViewRoles).toHaveBeenCalledTimes(3);
    expect(memberMenuItems(MERT_VIEW, context(false), TEXT, onViewRoles).some(
      (entry) => entry.id === "viewRoles",
    )).toBe(false);
  });

  it("opens from the Menu key and Shift+F10 only", () => {
    expect(opensContextMenu("ContextMenu", false)).toBe(true);
    expect(opensContextMenu("F10", true)).toBe(true);
    expect(opensContextMenu("F10", false)).toBe(false);
    expect(opensContextMenu("Enter", false)).toBe(false);
  });

  it("offers Offer ownership to the owner only", () => {
    if (MERT_VIEW === undefined) throw new Error("no view");
    expect(labels(memberMenuItems(MERT_VIEW, context(true), TEXT))).toContain("Offer ownership\u2026");
    expect(labels(memberMenuItems(MERT_VIEW, context(false), TEXT))).not.toContain("Offer ownership\u2026");
  });

  it("starts the offer for that member, with focus landing on the member's row", () => {
    if (MERT_VIEW === undefined) throw new Error("no view");
    const onTransfer = vi.fn();
    const item = memberMenuItems(MERT_VIEW, context(true, onTransfer), TEXT).find(
      (entry) => entry.id === "offerOwnership",
    );
    if (item !== undefined && "onSelect" in item) void item.onSelect();
    expect(onTransfer).toHaveBeenCalledWith(MERT, "Mert", expect.any(Function));
  });
});

describe("every reader's person actions on another member (owner, 2026-09-28)", () => {
  function view() {
    if (MERT_VIEW === undefined) throw new Error("no view");
    return MERT_VIEW;
  }

  it("offers a regular member Add friend and Block for someone who is no contact, and nothing gated", () => {
    expect(labels(memberMenuItems(view(), context(false), TEXT))).toEqual(["Add friend", "Block\u2026", "Report"]);
  });

  it("follows the contact state: Message and Remove friend for a friend, no Add friend while a request is pending, Unblock once blocked", () => {
    expect(labels(memberMenuItems(view(), context(false, vi.fn(), "accepted"), TEXT))).toEqual([
      "Message",
      "Remove friend\u2026",
      "Block\u2026",
      "Report",
    ]);
    expect(labels(memberMenuItems(view(), context(false, vi.fn(), "pending"), TEXT))).toEqual(["Block\u2026", "Report"]);
    expect(labels(memberMenuItems(view(), context(false, vi.fn(), "ignored"), TEXT))).toEqual([
      "Add friend",
      "Block\u2026",
      "Report",
    ]);
    expect(labels(memberMenuItems(view(), context(false, vi.fn(), "blocked"), TEXT))).toEqual(["Unblock\u2026", "Report"]);
  });

  it("keeps the owner's gated actions after the person actions, apart", () => {
    const owner = labels(memberMenuItems(view(), context(true), TEXT));
    expect(owner.slice(0, 4)).toEqual(["Add friend", "Block\u2026", "Report", "---"]);
    expect(owner).toContain("Remove from Space");
    expect(owner).toContain("Offer ownership\u2026");
  });

  it("gives the reader's own row no person actions, only Leave Space", () => {
    const [own] = memberViews(
      [{ ...MERT_MEMBER, accountId: LOCAL, isLocal: true }],
      null,
      { localAccountId: LOCAL, localName: null, youLabel: "You", contacts: [], memberNames: new Map() },
      [],
    );
    if (own === undefined) throw new Error("no view");
    expect(labels(memberMenuItems(own, context(false), TEXT))).toEqual(["Leave Space"]);
  });

  it("says a request is on its way on Add friend, which cannot be chosen again meanwhile", () => {
    const items = memberMenuItems(view(), context(false, vi.fn(), null, vi.fn(), new Set([MERT])), TEXT);
    const addFriend = items.find((entry) => entry.id === "addFriend");
    expect(addFriend).toMatchObject({ label: TEXT.scopedSpaces.memberAddFriendSending, disabled: true });
    const other = memberMenuItems(view(), context(false, vi.fn(), null, vi.fn(), new Set([LOCAL])), TEXT);
    expect(other.find((entry) => entry.id === "addFriend")).toMatchObject({
      label: "Add friend",
      disabled: false,
    });
  });

  it("sends Add friend through the member's own action, not the Add person dialog", () => {
    const onRelation = vi.fn();
    const item = memberMenuItems(view(), context(false, vi.fn(), null, onRelation), TEXT).find(
      (entry) => entry.id === "addFriend",
    );
    if (item !== undefined && "onSelect" in item) void item.onSelect();
    expect(onRelation).toHaveBeenCalledWith("addFriend", MERT, "Mert");
  });

  it("runs the chosen action for that member", () => {
    const onRelation = vi.fn();
    const block = memberMenuItems(view(), context(false, vi.fn(), null, onRelation), TEXT).find(
      (entry) => entry.id === "block",
    );
    if (block !== undefined && "onSelect" in block) void block.onSelect();
    expect(onRelation).toHaveBeenCalledWith("block", MERT, "Mert");
  });

  it("ends a friendship through Remove friend, a danger item, only for a friend", () => {
    const onRelation = vi.fn();
    const items = memberMenuItems(view(), context(false, vi.fn(), "accepted", onRelation), TEXT);
    const remove = items.find((entry) => entry.id === "removeFriend");
    expect(remove !== undefined && "tone" in remove ? remove.tone : null).toBe("danger");
    if (remove !== undefined && "onSelect" in remove) void remove.onSelect();
    expect(onRelation).toHaveBeenCalledWith("removeFriend", MERT, "Mert");
    const stranger = memberMenuItems(view(), context(false, vi.fn(), null, vi.fn()), TEXT);
    expect(stranger.some((entry) => entry.id === "removeFriend")).toBe(false);
  });
});

describe("memberRelationActions", () => {
  it("maps each contact state to its person actions", () => {
    expect(memberRelationActions(null)).toEqual(["addFriend", "block"]);
    expect(memberRelationActions("accepted")).toEqual(["message", "removeFriend", "block"]);
    expect(memberRelationActions("pending")).toEqual(["block"]);
    expect(memberRelationActions("ignored")).toEqual(["addFriend", "block"]);
    expect(memberRelationActions("blocked")).toEqual(["unblock"]);
  });
});
