import { describe, expect, it, vi } from "vitest";

import type { GroupInfo } from "../../bridge/groupsBridge";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import { pairingPending, botAddableRooms, botAddSucceeded, botRoomInvite, botUnpairRequest } from "./botsModel";

it("stops waiting when the bot arrives or the pairing expires", () => {
  expect(pairingPending("a", { pairing: ["a"], bots: [] })).toBe(true);
  expect(pairingPending("a", { pairing: ["a"], bots: [{ account: "a" }] })).toBe(false);
  expect(pairingPending("a", { pairing: [], bots: [] })).toBe(false);
});

const SPACE = "1".repeat(64);
const GROUP = "2".repeat(64);

function space(permissions: ScopedPermission[], extra: Record<string, unknown> = {}) {
  return {
    spaceId: SPACE, name: "Space", ownerAccountId: null, isOwner: false, isMember: true,
    permissions, isAdmin: false, channelCount: 0, avatar: null, archived: false,
    keysNeedUpdate: false,
    ...extra,
  };
}

function group(extra: Partial<GroupInfo> = {}): GroupInfo {
  return {
    groupId: GROUP, name: "Group", description: null, textChannelId: "c", voiceChannelId: "v",
    memberCount: 2, previewMembers: [], avatarOperationId: null, lastActivityMs: 0,
    previewOperationId: null, unreadCount: null, unreadPartial: false, ongoingCall: false,
    revision: 0, isOwner: false, isAdmin: false, canInvite: true, canEditInfo: false,
    canStream: true, everyoneInvites: true, everyoneEdits: false, requiresApproval: false,
    history: "from_join", syncing: false, archived: false, keysNeedUpdate: false, locked: false,
    ...extra,
  };
}

describe("botAddableRooms", () => {
  it("keeps spaces an admin or invite holder may invite to, and groups with the right", () => {
    const rooms = botAddableRooms(
      { spaces: [space(["invite"])], syncing: [] },
      [group()],
    );
    expect(rooms.map((room) => room.kind)).toEqual(["group", "space"]);
  });

  it("drops archived and no-right rooms", () => {
    const rooms = botAddableRooms(
      { spaces: [space([], { archived: true }), space([])], syncing: [] },
      [group({ canInvite: false }), group({ archived: true })],
    );
    expect(rooms).toEqual([]);
  });

  it("shows one row when a room appears as both a Space and a group", () => {
    const rooms = botAddableRooms(
      { spaces: [space(["invite"])], syncing: [] },
      [group({ groupId: SPACE, name: "Space" })],
    );
    expect(rooms).toEqual([{ id: SPACE, name: "Space", kind: "group" }]);
  });
});

describe("botAddSucceeded", () => {
  it("counts only a join or an existing membership as success", () => {
    expect(botAddSucceeded("joined")).toBe(true);
    expect(botAddSucceeded("already_member")).toBe(true);
    for (const refusal of ["not_allowed", "owners_only", "unverified", "rate_limited"] as const) {
      expect(botAddSucceeded(refusal)).toBe(false);
    }
  });
});

describe("botRoomInvite", () => {
  const BOT = "3".repeat(64);
  const invitation = (pendingApproval: boolean, linkText: string | null) => ({
    accountId: BOT, operationId: "op", pendingApproval, linkText, failed: false,
  });

  it("makes a group's invite under the group's rules and never a Space link for it", async () => {
    const inviteToGroup = vi.fn(async () => invitation(false, "yapinvite1:group"));
    const createInviteLink = vi.fn(async () => ({ linkText: "yapinvite1:space" }));
    await expect(
      botRoomInvite({ id: GROUP, name: "Group", kind: "group" }, BOT, { inviteToGroup, createInviteLink }),
    ).resolves.toEqual({ kind: "link", linkText: "yapinvite1:group" });
    expect(inviteToGroup).toHaveBeenCalledWith(GROUP, BOT);
    expect(createInviteLink).not.toHaveBeenCalled();
  });

  it("sends nothing while a group invite waits for an admin's approval", async () => {
    const inviteToGroup = vi.fn(async () => invitation(true, null));
    const createInviteLink = vi.fn();
    await expect(
      botRoomInvite({ id: GROUP, name: "Group", kind: "group" }, BOT, { inviteToGroup, createInviteLink }),
    ).resolves.toEqual({ kind: "pending" });
  });

  it("makes a Space's targeted invite link", async () => {
    const inviteToGroup = vi.fn();
    const createInviteLink = vi.fn(async () => ({ linkText: "yapinvite1:space" }));
    await expect(
      botRoomInvite({ id: SPACE, name: "Space", kind: "space" }, BOT, { inviteToGroup, createInviteLink }),
    ).resolves.toEqual({ kind: "link", linkText: "yapinvite1:space" });
    expect(createInviteLink).toHaveBeenCalledWith(SPACE, BOT);
    expect(inviteToGroup).not.toHaveBeenCalled();
  });
});

describe("botUnpairRequest", () => {
  it("asks before it unpairs, and unpairs only from the confirmed action", async () => {
    const run = vi.fn(async () => ({ ok: true as const }));
    const request = botUnpairRequest(
      "4".repeat(64),
      { unpairTitle: "Unpair this bot?", unpairDescription: "It stays.", unpairConfirm: "Unpair" },
      "Cancel",
      run,
    );
    expect(request.title).toBe("Unpair this bot?");
    expect(request.tone).toBe("danger");
    expect(request.confirmLabel).toBe("Unpair");
    expect(run).not.toHaveBeenCalled();
    await expect(request.action?.(new AbortController().signal)).resolves.toEqual({ ok: true });
    expect(run).toHaveBeenCalledTimes(1);
  });
});
