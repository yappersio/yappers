import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { parseScopedSpacesDashboard, scopedSpacesDashboard } from "./scopedSpacesDashboardBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const account = "a".repeat(64), spaceId = "b".repeat(64), channelId = "c".repeat(64);
function fixture() {
  return { accountId: account, spaces: [{ spaceId, memberCount: 2, onlineCount: null, unreadCount: 100,
    mentionCount: 0, mentionsPartial: true, lastActivityMs: null, channels: [{ channelId, name: "general",
      icon: null, isPrivate: true, mode: "read_only", channelType: "text", unreadCount: 100,
      mentionCount: 0, mentionsPartial: true, lastActivityMs: null, participants: [] as unknown[] }] }] };
}
beforeEach(() => vi.mocked(invoke).mockReset());

describe("local Spaces dashboard bridge", () => {
  it("keeps unknown counts/activity and partial zero mentions explicit through one read-only command", async () => {
    vi.mocked(invoke).mockResolvedValue(fixture());
    const rows = await scopedSpacesDashboard(account);
    expect(invoke).toHaveBeenCalledExactlyOnceWith("scoped_spaces_dashboard");
    expect(rows[0]).toMatchObject({ onlineCount: null, lastActivityMs: null, mentionCount: 0, mentionsPartial: true });
    expect(rows[0].channels[0]).toMatchObject({ isPrivate: true, mode: "read_only", mentionsPartial: true });
  });
  it("rejects an invalid caller before invoking and another account's late response", async () => {
    await expect(scopedSpacesDashboard("invalid")).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
    expect(() => parseScopedSpacesDashboard(fixture(), "f".repeat(64))).toThrow("account changed");
  });
  it("rejects unsafe or contradictory counts, missing partial flags, and unrecognized shapes", () => {
    for (const change of [
      (row: ReturnType<typeof fixture>) => { row.spaces[0].onlineCount = 3 as unknown as null; },
      (row: ReturnType<typeof fixture>) => { row.spaces[0].mentionCount = 101; },
      (row: ReturnType<typeof fixture>) => { row.spaces[0].lastActivityMs = Number.MAX_SAFE_INTEGER + 1 as unknown as null; },
      (row: ReturnType<typeof fixture>) => { delete (row.spaces[0] as Partial<typeof row.spaces[0]>).mentionsPartial; },
      (row: ReturnType<typeof fixture>) => { row.spaces[0].channels[0].mode = "write_only"; },
      (row: ReturnType<typeof fixture>) => { Object.assign(row.spaces[0], { raw: "unexpected" }); },
    ]) { const value = fixture(); change(value); expect(() => parseScopedSpacesDashboard(value, account)).toThrow(); }
  });
  it("rejects duplicate Spaces/channels/people and participants attached to a text channel", () => {
    const duplicatedSpace = fixture(); duplicatedSpace.spaces.push(duplicatedSpace.spaces[0]);
    expect(() => parseScopedSpacesDashboard(duplicatedSpace, account)).toThrow("Duplicate Dashboard Space");
    const duplicatedChannel = fixture(); duplicatedChannel.spaces[0].channels.push(duplicatedChannel.spaces[0].channels[0]);
    expect(() => parseScopedSpacesDashboard(duplicatedChannel, account)).toThrow("Duplicate Dashboard channel");
    const voice = fixture(); const channel = voice.spaces[0].channels[0]; channel.channelType = "voice";
    const person = { accountId: "d".repeat(64), displayName: "Deniz", blocked: false, muted: false, deafened: false };
    channel.participants = [person];
    expect(parseScopedSpacesDashboard(voice, account)[0].channels[0].participants).toHaveLength(1);
    channel.participants.push(person);
    expect(() => parseScopedSpacesDashboard(voice, account)).toThrow("participants are invalid");
    channel.participants = [person]; channel.channelType = "text";
    expect(() => parseScopedSpacesDashboard(voice, account)).toThrow("participants are invalid");
  });
});


it("validates a bounded named dashboard selection and refuses an unrelated Space reply", async () => {
  vi.mocked(invoke).mockResolvedValue(fixture());
  await scopedSpacesDashboard(account, [spaceId]);
  expect(invoke).toHaveBeenLastCalledWith("scoped_spaces_dashboard", { spaceIds: [spaceId] });
  await expect(scopedSpacesDashboard(account, ["d".repeat(64)])).rejects.toThrow("Unexpected dashboard Space");
  vi.mocked(invoke).mockClear();
  for (const invalid of [["invalid"], [spaceId, spaceId], Array.from({ length: 201 }, (_, index) => index.toString(16).padStart(64,"0"))]) {
    await expect(scopedSpacesDashboard(account, invalid)).rejects.toThrow();
  }
  expect(invoke).not.toHaveBeenCalled();
});
