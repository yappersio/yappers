import { describe, expect, it, vi } from "vitest";

import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { SCOPED_PERMISSIONS } from "../../bridge/scopedValidation";
import { enCatalog } from "../../i18n/catalogs/en";
import type { HubMenuItem } from "../../shared/ui/primitive/HubMenu";

import { memberMenuItems, opensContextMenu, type MemberRowContext } from "./ScopedMemberRow";
import { memberViews } from "./memberSections";

const SPACE_ID = "a".repeat(64);
const LOCAL = "c".repeat(64);
const MERT = "d".repeat(64);
const TEXT = enCatalog.scopedSpaces;

const MERT_MEMBER: ScopedSpaceMember = {
  accountId: MERT,
  isOwner: false,
  isLocal: false,
  displayName: "Mert",
  membershipOperationId: "e".repeat(64),
  isAdmin: false,
  roleIds: [],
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

function context(isOwner: boolean, onTransfer = vi.fn()): MemberRowContext {
  return {
    spaceId: SPACE_ID,
    standing: { isOwner, permissions: SCOPED_PERMISSIONS },
    moderation: { canKick: true, canBan: true, canUnban: true, canLeave: true, bans: [] },
    rolesEntry: null,
    held: SCOPED_PERMISSIONS,
    hidingSelf: false,
    nowMs: 0,
    register: () => {},
    onModerate: () => {},
    onTransfer,
  };
}

function labels(items: readonly HubMenuItem[]): string[] {
  return items.map((item) => item.label);
}

describe("a member row's menu (More and the context menu)", () => {
  it("opens from the Menu key and Shift+F10 only", () => {
    expect(opensContextMenu("ContextMenu", false)).toBe(true);
    expect(opensContextMenu("F10", true)).toBe(true);
    expect(opensContextMenu("F10", false)).toBe(false);
    expect(opensContextMenu("Enter", false)).toBe(false);
  });

  it("offers Transfer ownership to the owner only", () => {
    if (MERT_VIEW === undefined) throw new Error("no view");
    expect(labels(memberMenuItems(MERT_VIEW, context(true), TEXT))).toContain("Transfer ownership…");
    expect(labels(memberMenuItems(MERT_VIEW, context(false), TEXT))).not.toContain("Transfer ownership…");
  });

  it("starts the transfer for that member, with focus landing on the member's row", () => {
    if (MERT_VIEW === undefined) throw new Error("no view");
    const onTransfer = vi.fn();
    const item = memberMenuItems(MERT_VIEW, context(true, onTransfer), TEXT).find(
      (entry) => entry.id === "transferOwnership",
    );
    void item?.onSelect();
    expect(onTransfer).toHaveBeenCalledWith(MERT, "Mert", expect.any(Function));
  });
});
