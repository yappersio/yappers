import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedChannelPermissions,
  scopedSetChannelPermissionOverride,
} from "./scopedChannelPermissionsBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const SPACE_ID = "1".repeat(64);
const CHANNEL_ID = "2".repeat(64);
const ROLE_ID = "3".repeat(64);
const OPERATION_ID = "4".repeat(64);

const EVERYONE_LAYER = { target: { kind: "everyone" }, allow: [], deny: ["stream"] };
const ROLE_LAYER = {
  target: { kind: "role", roleId: ROLE_ID },
  allow: ["attach_files", "pin_messages"],
  deny: [],
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("scopedChannelPermissions", () => {
  it("pre-validates both ids before invoking", async () => {
    await expect(scopedChannelPermissions("short", CHANNEL_ID)).rejects.toThrow("spaceId is invalid");
    await expect(scopedChannelPermissions(SPACE_ID, "short")).rejects.toThrow("channelId is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("returns the account's permissions, the Everyone mask and every override", async () => {
    const response = {
      permissions: ["attach_files", "send_message"],
      everyone: ["send_message", "view_channel"],
      overrides: [EVERYONE_LAYER, ROLE_LAYER],
    };
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedChannelPermissions(SPACE_ID, CHANNEL_ID)).resolves.toEqual(response);
    expect(invoke).toHaveBeenCalledWith("scoped_channel_permissions", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
    });
  });

  it.each([
    ["extra top-level key", { permissions: [], everyone: [], overrides: [], extra: 1 }],
    ["a permission list out of order", { permissions: ["stream", "ban"], everyone: [], overrides: [] }],
    ["an unknown permission", { permissions: ["fly"], everyone: [], overrides: [] }],
    [
      "an unknown target kind",
      { permissions: [], everyone: [], overrides: [{ ...EVERYONE_LAYER, target: { kind: "member" } }] },
    ],
    [
      "a role target with an extra key",
      {
        permissions: [],
        everyone: [],
        overrides: [{ ...ROLE_LAYER, target: { kind: "role", roleId: ROLE_ID, name: "Mods" } }],
      },
    ],
    [
      "a bad role id",
      {
        permissions: [],
        everyone: [],
        overrides: [{ ...ROLE_LAYER, target: { kind: "role", roleId: "x" } }],
      },
    ],
    ["an override with an extra key", { permissions: [], everyone: [], overrides: [{ ...ROLE_LAYER, mode: 1 }] }],
  ])("rejects: %s", async (_label, response) => {
    vi.mocked(invoke).mockResolvedValue(response);
    await expect(scopedChannelPermissions(SPACE_ID, CHANNEL_ID)).rejects.toThrow();
  });
});

describe("scopedSetChannelPermissionOverride", () => {
  it("sends the target and both lists in ascending order and answers the operation id", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    const response = await scopedSetChannelPermissionOverride(
      SPACE_ID,
      CHANNEL_ID,
      { kind: "role", roleId: ROLE_ID },
      ["stream", "attach_files"],
      ["pin_messages"],
    );
    expect(response).toEqual({ operationId: OPERATION_ID });
    expect(invoke).toHaveBeenCalledWith("scoped_set_channel_permission_override", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      target: { kind: "role", roleId: ROLE_ID },
      allow: ["attach_files", "stream"],
      deny: ["pin_messages"],
    });
  });

  it("clears a rule with two empty lists", async () => {
    vi.mocked(invoke).mockResolvedValue({ operationId: OPERATION_ID });
    await scopedSetChannelPermissionOverride(SPACE_ID, CHANNEL_ID, { kind: "everyone" }, [], []);
    expect(invoke).toHaveBeenCalledWith("scoped_set_channel_permission_override", {
      spaceId: SPACE_ID,
      channelId: CHANNEL_ID,
      target: { kind: "everyone" },
      allow: [],
      deny: [],
    });
  });

  it("refuses a target with keys beyond its kind's own", async () => {
    const everyone = { kind: "everyone", roleId: ROLE_ID } as never;
    await expect(
      scopedSetChannelPermissionOverride(SPACE_ID, CHANNEL_ID, everyone, [], []),
    ).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });

  it.each([
    ["a bad space id", "short", CHANNEL_ID, { kind: "everyone" }, [], []],
    ["a bad channel id", SPACE_ID, "short", { kind: "everyone" }, [], []],
    ["a bad role id", SPACE_ID, CHANNEL_ID, { kind: "role", roleId: "x" }, [], []],
    ["an unknown target kind", SPACE_ID, CHANNEL_ID, { kind: "member" }, [], []],
    ["a permission a channel does not override", SPACE_ID, CHANNEL_ID, { kind: "everyone" }, ["ban"], []],
    ["a permission twice", SPACE_ID, CHANNEL_ID, { kind: "everyone" }, ["stream", "stream"], []],
    ["a permission both allowed and denied", SPACE_ID, CHANNEL_ID, { kind: "everyone" }, ["stream"], ["stream"]],
  ] as const)("refuses %s before invoking", async (_label, space, channel, target, allow, deny) => {
    await expect(
      scopedSetChannelPermissionOverride(space, channel, target as never, allow as never, deny as never),
    ).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
});
