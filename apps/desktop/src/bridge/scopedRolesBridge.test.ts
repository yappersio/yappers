import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  isScopedRoleName,
  SCOPED_ROLE_NAME_MAX_BYTES,
  scopedAppointAdmin,
  scopedAssignRole,
  scopedDefineRole,
  scopedDeleteRole,
  scopedRemoveAdmin,
  scopedSpaceRoles,
  scopedTransferOwnership,
  scopedUnassignRole,
  scopedUpdateRole,
  type ScopedOperationResponse,
  type ScopedOperationsResponse,
  type ScopedPermission,
} from "./scopedRolesBridge";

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
  memberCount: 2,
};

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

describe("scopedSpaceRoles", () => {
  it("pre-validates spaceId before invoking", async () => {
    await expect(scopedSpaceRoles("short")).rejects.toThrow("spaceId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("returns the parsed roles in the backend's order", async () => {
    const helpers = { roleId: "6".repeat(64), name: "Helpers", permissions: [], memberCount: 0 };
    vi.mocked(invoke).mockResolvedValue({ roles: [MODERATORS, helpers] });
    const response = await scopedSpaceRoles(SPACE_ID);
    expect(invoke).toHaveBeenCalledWith("scoped_space_roles", { spaceId: SPACE_ID });
    expect(response).toEqual({ roles: [MODERATORS, helpers] });
  });

  it.each([
    ["extra top-level key", { roles: [], extra: true }],
    ["extra role key", { roles: [{ ...MODERATORS, color: "red" }] }],
    ["bad roleId", { roles: [{ ...MODERATORS, roleId: "short" }] }],
    ["empty name", { roles: [{ ...MODERATORS, name: "" }] }],
    ["permissions as a raw mask", { roles: [{ ...MODERATORS, permissions: 448 }] }],
    ["unknown permission", { roles: [{ ...MODERATORS, permissions: ["administrator"] }] }],
    ["unsorted permissions", { roles: [{ ...MODERATORS, permissions: ["kick", "ban"] }] }],
    ["duplicate permission", { roles: [{ ...MODERATORS, permissions: ["ban", "ban"] }] }],
    ["negative memberCount", { roles: [{ ...MODERATORS, memberCount: -1 }] }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedSpaceRoles(SPACE_ID)).rejects.toThrow();
  });
});

describe("scopedDefineRole/scopedUpdateRole", () => {
  it("pre-validates ids, the name and the permission names before invoking", async () => {
    await expect(scopedDefineRole("bad", "Mods", [])).rejects.toThrow("spaceId is invalid");
    await expect(scopedDefineRole(SPACE_ID, "", [])).rejects.toThrow("name is invalid");
    await expect(scopedDefineRole(SPACE_ID, " Mods", [])).rejects.toThrow("name is invalid");
    await expect(scopedDefineRole(SPACE_ID, "r".repeat(101), [])).rejects.toThrow(
      "name is invalid",
    );
    await expect(
      scopedDefineRole(SPACE_ID, "Mods", ["kick", "kick"]),
    ).rejects.toThrow("permissions is invalid");
    await expect(
      scopedDefineRole(SPACE_ID, "Mods", ["administrator" as unknown as ScopedPermission]),
    ).rejects.toThrow("permissions is invalid");
    await expect(scopedUpdateRole(SPACE_ID, "A".repeat(64), "Mods", [])).rejects.toThrow(
      "roleId is invalid",
    );
    await expect(scopedUpdateRole(SPACE_ID, ROLE_ID, "Mods\n", [])).rejects.toThrow(
      "name is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();
  });

  it("defines a role with its permissions in ascending order and returns its id", async () => {
    vi.mocked(invoke).mockResolvedValue({ roleId: ROLE_ID });
    const response = await scopedDefineRole(SPACE_ID, "Moderators", ["unban", "kick", "ban"]);
    expect(invoke).toHaveBeenCalledWith("scoped_define_role", {
      spaceId: SPACE_ID,
      name: "Moderators",
      permissions: ["ban", "kick", "unban"],
    });
    expect(response).toEqual({ roleId: ROLE_ID });
  });

  it("updates a role's name and permissions in full", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    const response = await scopedUpdateRole(SPACE_ID, ROLE_ID, "Helpers", [
      "view_channel",
      "delete_others_messages",
    ]);
    expect(invoke).toHaveBeenCalledWith("scoped_update_role", {
      spaceId: SPACE_ID,
      roleId: ROLE_ID,
      name: "Helpers",
      permissions: ["delete_others_messages", "view_channel"],
    });
    expect(response).toEqual({ operationId: OPERATION_ID });
  });

  it("rejects a define response with an extra key or a malformed role id", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ roleId: ROLE_ID, operationId: OPERATION_ID });
    await expect(scopedDefineRole(SPACE_ID, "Mods", [])).rejects.toThrow();
    vi.mocked(invoke).mockResolvedValueOnce({ roleId: "short" });
    await expect(scopedDefineRole(SPACE_ID, "Mods", [])).rejects.toThrow();
  });
});

type SingleWrite = () => Promise<ScopedOperationResponse>;
type SeveralWrite = () => Promise<ScopedOperationsResponse>;

/** Label, the Tauri command it invokes with its arguments, and the wrapper itself. */
const SINGLE_WRITES: [string, string, Record<string, string>, SingleWrite][] = [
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
    "scopedTransferOwnership",
    "scoped_transfer_ownership",
    { spaceId: SPACE_ID, accountId: ACCOUNT_ID },
    () => scopedTransferOwnership(SPACE_ID, ACCOUNT_ID),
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
    await expect(scopedTransferOwnership("bad", ACCOUNT_ID)).rejects.toThrow(
      "spaceId is invalid",
    );
    await expect(scopedTransferOwnership(SPACE_ID, "short")).rejects.toThrow(
      "accountId is invalid",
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
