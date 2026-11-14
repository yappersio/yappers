import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  isScopedRoleColor,
  isScopedRoleName,
  SCOPED_ROLE_COLOR_MAX,
  SCOPED_ROLE_NAME_MAX_BYTES,
  scopedAppointAdmin,
  scopedAssignRole,
  scopedDefineRole,
  scopedDeleteRole,
  scopedMemberRoleLook,
  scopedRemoveAdmin,
  scopedSpaceRoles,
  scopedAcceptOwnership,
  scopedCloseOwnershipOffer,
  scopedOfferOwnership,
  scopedUnassignRole,
  scopedUpdateRole,
  type ScopedOperationResponse,
  type ScopedOperationsResponse,
  type ScopedPermission,
  type ScopedRoleLook,
  type ScopedRoleSummary,
} from "./scopedRolesBridge";
import { isScopedIconId, SCOPED_ICON_ID_MAX_BYTES } from "./scopedValidation";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const ROLE_ID = "2".repeat(64);
const ACCOUNT_ID = "3".repeat(64);
const OPERATION_ID = "4".repeat(64);
const SECOND_OPERATION_ID = "5".repeat(64);

const MODERATORS = {
  roleId: ROLE_ID,
  name: "Moderators",
  permissions: ["ban", "kick", "unban"],
  color: 0x3498db,
  badge: "crossed-swords",
  hoist: true,
  memberCount: 2,
};
const PLAIN: ScopedRoleLook = { color: null, badge: null, hoist: false };

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("isScopedRoleName", () => {
  it("admits a name bounded like a channel name", () => {
    expect(isScopedRoleName("Moderators")).toBe(true);
    expect(isScopedRoleName("Çevirmenler")).toBe(true);
    expect(isScopedRoleName("r".repeat(SCOPED_ROLE_NAME_MAX_BYTES))).toBe(true);
  });

  it.each([
    ["empty", ""],
    ["surrounding whitespace", " Moderators "],
    ["a control character", "Mods\u0007"],
    ["over the byte bound", "r".repeat(SCOPED_ROLE_NAME_MAX_BYTES + 1)],
    ["over the byte bound in UTF-8", "ç".repeat(51)],
    ["not a string", 7],
  ])("refuses %s", (_label, value) => {
    expect(isScopedRoleName(value)).toBe(false);
  });
});

describe("isScopedRoleColor/isScopedIconId", () => {
  it("admits an RGB value and a kebab-case ASCII icon id within its bound", () => {
    for (const color of [0, 0x3498db, SCOPED_ROLE_COLOR_MAX]) {
      expect(isScopedRoleColor(color)).toBe(true);
    }
    const widest = "b".repeat(SCOPED_ICON_ID_MAX_BYTES);
    for (const id of ["crown", "crossed-swords", "3d-hammer", widest]) {
      expect(isScopedIconId(id)).toBe(true);
    }
  });

  it.each([-1, SCOPED_ROLE_COLOR_MAX + 1, 1.5, Number.NaN, "0x3498db", null])(
    "refuses the colour %s",
    (color) => {
      expect(isScopedRoleColor(color)).toBe(false);
    },
  );

  it.each([
    "",
    "-",
    "Crown",
    "crossed_swords",
    "crossed swords",
    "-crown",
    "crown-",
    "crossed--swords",
    String.fromCharCode(0x6b, 0x131, 0x6c, 0x131, 0xe7),
    "b".repeat(SCOPED_ICON_ID_MAX_BYTES + 1),
  ])("refuses the icon id %j", (id) => {
    expect(isScopedIconId(id)).toBe(false);
  });
});

describe("scopedMemberRoleLook", () => {
  const role = (roleId: string, look: Partial<ScopedRoleLook>): ScopedRoleSummary => ({
    roleId,
    name: roleId,
    permissions: [],
    memberCount: 1,
    ...PLAIN,
    ...look,
  });
  const ROLES = [
    role("top", {}),
    role("red", { color: 0xff0000 }),
    role("crowned", { badge: "crown", hoist: true }),
    role("blue", { color: 0x0000ff, badge: "wave", hoist: true }),
  ];

  it("takes the colour, badge and group each from the first role with one", () => {
    expect(scopedMemberRoleLook(["top", "red", "crowned", "blue"], ROLES)).toEqual({
      color: 0xff0000,
      badge: "crown",
      hoistRoleId: "crowned",
    });
    expect(scopedMemberRoleLook(["blue", "red"], ROLES)).toEqual({
      color: 0x0000ff,
      badge: "wave",
      hoistRoleId: "blue",
    });
  });

  it("is plain and ungrouped for a member with no styled role, and skips an unknown role", () => {
    const plain = { color: null, badge: null, hoistRoleId: null };
    expect(scopedMemberRoleLook([], ROLES)).toEqual(plain);
    expect(scopedMemberRoleLook(["gone", "top"], ROLES)).toEqual(plain);
  });
});

describe("scopedSpaceRoles", () => {
  it("pre-validates spaceId before invoking", async () => {
    await expect(scopedSpaceRoles("short")).rejects.toThrow("spaceId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("returns the parsed roles and open offers in the backend's order", async () => {
    const helpers = {
      roleId: "6".repeat(64),
      name: "Helpers",
      permissions: [],
      ...PLAIN,
      memberCount: 0,
    };
    const offer = {
      offerId: OPERATION_ID,
      heirAccountId: ACCOUNT_ID,
      mine: true,
      byMe: false,
    };
    vi.mocked(invoke).mockResolvedValue({ roles: [MODERATORS, helpers], offers: [offer] });
    const response = await scopedSpaceRoles(SPACE_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_space_roles", { spaceId: SPACE_ID });
    expect(response).toEqual({ roles: [MODERATORS, helpers], offers: [offer] });
  });

  it.each([
    ["extra top-level key", { roles: [], offers: [], extra: true }],
    ["missing offers", { roles: [] }],
    ["extra role key", { roles: [{ ...MODERATORS, position: 1 }], offers: [] }],
    [
      "missing look key",
      { roles: [{ roleId: ROLE_ID, name: "M", permissions: [], memberCount: 0 }], offers: [] },
    ],
    ["colour as a name", { roles: [{ ...MODERATORS, color: "red" }], offers: [] }],
    [
      "colour past white",
      { roles: [{ ...MODERATORS, color: SCOPED_ROLE_COLOR_MAX + 1 }], offers: [] },
    ],
    ["badge not kebab-case", { roles: [{ ...MODERATORS, badge: "Crossed_Swords" }], offers: [] }],
    ["badge over its bound", { roles: [{ ...MODERATORS, badge: "b".repeat(49) }], offers: [] }],
    ["hoist not a boolean", { roles: [{ ...MODERATORS, hoist: 1 }], offers: [] }],
    ["bad roleId", { roles: [{ ...MODERATORS, roleId: "short" }], offers: [] }],
    ["empty name", { roles: [{ ...MODERATORS, name: "" }], offers: [] }],
    ["permissions as a raw mask", { roles: [{ ...MODERATORS, permissions: 448 }], offers: [] }],
    [
      "unknown permission",
      { roles: [{ ...MODERATORS, permissions: ["administrator"] }], offers: [] },
    ],
    [
      "unsorted permissions",
      { roles: [{ ...MODERATORS, permissions: ["kick", "ban"] }], offers: [] },
    ],
    [
      "duplicate permission",
      { roles: [{ ...MODERATORS, permissions: ["ban", "ban"] }], offers: [] },
    ],
    ["negative memberCount", { roles: [{ ...MODERATORS, memberCount: -1 }], offers: [] }],
    [
      "bad offer id",
      {
        roles: [],
        offers: [{ offerId: "short", heirAccountId: ACCOUNT_ID, mine: true, byMe: false }],
      },
    ],
    [
      "bad heir id",
      {
        roles: [],
        offers: [{ offerId: OPERATION_ID, heirAccountId: "short", mine: true, byMe: false }],
      },
    ],
    [
      "mine not a boolean",
      {
        roles: [],
        offers: [{ offerId: OPERATION_ID, heirAccountId: ACCOUNT_ID, mine: 1, byMe: false }],
      },
    ],
    [
      "extra offer key",
      {
        roles: [],
        offers: [
          {
            offerId: OPERATION_ID,
            heirAccountId: ACCOUNT_ID,
            mine: true,
            byMe: false,
            offeredAtMs: 1,
          },
        ],
      },
    ],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedSpaceRoles(SPACE_ID)).rejects.toThrow();
  });
});

describe("scopedDefineRole/scopedUpdateRole", () => {
  it("pre-validates ids, the name and the permission names before invoking", async () => {
    await expect(scopedDefineRole("bad", "Mods", [], PLAIN)).rejects.toThrow(
      "spaceId is invalid",
    );
    await expect(scopedDefineRole(SPACE_ID, "", [], PLAIN)).rejects.toThrow("name is invalid");
    await expect(scopedDefineRole(SPACE_ID, " Mods", [], PLAIN)).rejects.toThrow(
      "name is invalid",
    );
    await expect(scopedDefineRole(SPACE_ID, "r".repeat(101), [], PLAIN)).rejects.toThrow(
      "name is invalid",
    );
    await expect(
      scopedDefineRole(SPACE_ID, "Mods", ["kick", "kick"], PLAIN),
    ).rejects.toThrow("permissions is invalid");
    await expect(
      scopedDefineRole(
        SPACE_ID,
        "Mods",
        ["administrator" as unknown as ScopedPermission],
        PLAIN,
      ),
    ).rejects.toThrow("permissions is invalid");
    await expect(
      scopedUpdateRole(SPACE_ID, "A".repeat(64), "Mods", [], PLAIN),
    ).rejects.toThrow("roleId is invalid");
    await expect(scopedUpdateRole(SPACE_ID, ROLE_ID, "Mods\n", [], PLAIN)).rejects.toThrow(
      "name is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();
  });

  it("pre-validates the look before invoking", async () => {
    const looks: ScopedRoleLook[] = [
      { ...PLAIN, color: SCOPED_ROLE_COLOR_MAX + 1 },
      { ...PLAIN, color: -1 },
      { ...PLAIN, color: 1.5 },
      { ...PLAIN, badge: "Crown" },
      { ...PLAIN, badge: "" },
      { ...PLAIN, badge: "b".repeat(SCOPED_ICON_ID_MAX_BYTES + 1) },
      { ...PLAIN, hoist: "yes" as unknown as boolean },
    ];
    for (const look of looks) {
      await expect(scopedDefineRole(SPACE_ID, "Mods", [], look)).rejects.toThrow(/is invalid/);
      await expect(scopedUpdateRole(SPACE_ID, ROLE_ID, "Mods", [], look)).rejects.toThrow(
        /is invalid/,
      );
    }
    expect(invoke).not.toHaveBeenCalled();
  });

  it("defines a role with its permissions in ascending order and returns its id", async () => {
    vi.mocked(invoke).mockResolvedValue({ roleId: ROLE_ID });
    const look = { color: 0x3498db, badge: "crossed-swords", hoist: true };
    const response = await scopedDefineRole(
      SPACE_ID,
      "Moderators",
      ["unban", "kick", "ban"],
      look,
    );
    expect(invoke).toHaveBeenCalledWith("scoped_define_role", {
      spaceId: SPACE_ID,
      name: "Moderators",
      permissions: ["ban", "kick", "unban"],
      color: 0x3498db,
      badge: "crossed-swords",
      hoist: true,
    });
    expect(response).toEqual({ roleId: ROLE_ID });
  });

  it("updates a role's name, permissions and look in full, a null clearing", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    const response = await scopedUpdateRole(
      SPACE_ID,
      ROLE_ID,
      "Helpers",
      ["view_channel", "delete_others_messages"],
      PLAIN,
    );
    expect(invoke).toHaveBeenCalledWith("scoped_update_role", {
      spaceId: SPACE_ID,
      roleId: ROLE_ID,
      name: "Helpers",
      permissions: ["delete_others_messages", "view_channel"],
      color: null,
      badge: null,
      hoist: false,
    });
    expect(response).toEqual({ operationId: OPERATION_ID });
  });

  it("rejects a define response with an extra key or a malformed role id", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ roleId: ROLE_ID, operationId: OPERATION_ID });
    await expect(scopedDefineRole(SPACE_ID, "Mods", [], PLAIN)).rejects.toThrow();
    vi.mocked(invoke).mockResolvedValueOnce({ roleId: "short" });
    await expect(scopedDefineRole(SPACE_ID, "Mods", [], PLAIN)).rejects.toThrow();
  });
});

type SingleWrite = () => Promise<ScopedOperationResponse>;
type SeveralWrite = () => Promise<ScopedOperationsResponse>;

/** Label, the Tauri command it invokes with its arguments, and the wrapper itself. */
const SINGLE_WRITES: [string, string, Record<string, string | null>, SingleWrite][] = [
  [
    "scopedDeleteRole",
    "scoped_delete_role",
    { spaceId: SPACE_ID, roleId: ROLE_ID },
    () => scopedDeleteRole(SPACE_ID, ROLE_ID),
  ],
  [
    "scopedAssignRole",
    "scoped_assign_role",
    { spaceId: SPACE_ID, roleId: ROLE_ID, accountId: ACCOUNT_ID },
    () => scopedAssignRole(SPACE_ID, ROLE_ID, ACCOUNT_ID),
  ],
  [
    "scopedAppointAdmin",
    "scoped_appoint_admin",
    { spaceId: SPACE_ID, accountId: ACCOUNT_ID },
    () => scopedAppointAdmin(SPACE_ID, ACCOUNT_ID),
  ],
  [
    "scopedOfferOwnership",
    "scoped_offer_ownership",
    { spaceId: SPACE_ID, accountId: ACCOUNT_ID, rootPassword: "pw" },
    () => scopedOfferOwnership(SPACE_ID, ACCOUNT_ID, "pw"),
  ],
  [
    "scopedAcceptOwnership",
    "scoped_accept_ownership",
    { spaceId: SPACE_ID, offerId: OPERATION_ID, rootPassword: null },
    () => scopedAcceptOwnership(SPACE_ID, OPERATION_ID),
  ],
  [
    "scopedCloseOwnershipOffer",
    "scoped_close_ownership_offer",
    { spaceId: SPACE_ID, offerId: OPERATION_ID, rootPassword: "pw" },
    () => scopedCloseOwnershipOffer(SPACE_ID, OPERATION_ID, "pw"),
  ],
];

const SEVERAL_WRITES: [string, string, Record<string, string>, SeveralWrite][] = [
  [
    "scopedUnassignRole",
    "scoped_unassign_role",
    { spaceId: SPACE_ID, roleId: ROLE_ID, accountId: ACCOUNT_ID },
    () => scopedUnassignRole(SPACE_ID, ROLE_ID, ACCOUNT_ID),
  ],
  [
    "scopedRemoveAdmin",
    "scoped_remove_admin",
    { spaceId: SPACE_ID, accountId: ACCOUNT_ID },
    () => scopedRemoveAdmin(SPACE_ID, ACCOUNT_ID),
  ],
];

describe("role and Admin writes", () => {
  it("pre-validate every id before invoking", async () => {
    await expect(scopedDeleteRole(SPACE_ID, "short")).rejects.toThrow("roleId is invalid");
    await expect(scopedAssignRole("bad", ROLE_ID, ACCOUNT_ID)).rejects.toThrow(
      "spaceId is invalid",
    );
    await expect(scopedAssignRole(SPACE_ID, ROLE_ID, "A".repeat(64))).rejects.toThrow(
      "accountId is invalid",
    );
    await expect(scopedUnassignRole(SPACE_ID, "x".repeat(64), ACCOUNT_ID)).rejects.toThrow(
      "roleId is invalid",
    );
    await expect(scopedAppointAdmin(SPACE_ID, "short")).rejects.toThrow("accountId is invalid");
    await expect(scopedRemoveAdmin("short", ACCOUNT_ID)).rejects.toThrow("spaceId is invalid");
    await expect(scopedOfferOwnership("bad", ACCOUNT_ID)).rejects.toThrow(
      "spaceId is invalid",
    );
    await expect(scopedOfferOwnership(SPACE_ID, "short")).rejects.toThrow(
      "accountId is invalid",
    );
    await expect(scopedAcceptOwnership(SPACE_ID, "short")).rejects.toThrow(
      "offerId is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();
  });

  it.each(SINGLE_WRITES)(
    "%s invokes %s and returns the authored operation id",
    async (_label, command, args, write) => {
      vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
      await expect(write()).resolves.toEqual({ operationId: OPERATION_ID });
      expect(invoke).toHaveBeenCalledWith(command, args);
    },
  );

  it.each(SEVERAL_WRITES)(
    "%s invokes %s and returns every removal it authored",
    async (_label, command, args, write) => {
      vi.mocked(invoke).mockResolvedValue({
        operationIds: [OPERATION_ID, SECOND_OPERATION_ID],
      });
      await expect(write()).resolves.toEqual({
        operationIds: [OPERATION_ID, SECOND_OPERATION_ID],
      });
      expect(invoke).toHaveBeenCalledWith(command, args);
    },
  );

  it.each(SEVERAL_WRITES)(
    "%s rejects an empty or malformed removal list",
    async (_label, _command, _args, write) => {
      vi.mocked(invoke).mockResolvedValueOnce({ operationIds: [] });
      await expect(write()).rejects.toThrow();
      vi.mocked(invoke).mockResolvedValueOnce({ operationIds: ["short"] });
      await expect(write()).rejects.toThrow();
      vi.mocked(invoke).mockResolvedValueOnce({ operationId: OPERATION_ID });
      await expect(write()).rejects.toThrow();
    },
  );
});
