import { describe, expect, it } from "vitest";
import { archivedChats, badgeLabel, reusableGroupPreview, freshChatPreferences, orderedChats, parseChatPreferences, spaceNotificationCount, type ChatRow } from "./chatModel";
import { DEFAULT_NOTIFICATION_PREFERENCES } from "../../app/notifications/notificationPreferences";
const id = (n: number) => n.toString(16).padStart(64,"0");
const row = (n: number, time: number, group = false): ChatRow => ({ key: `${group ? "group" : "dm"}:${id(n)}`, name: `Chat ${n}`, preview: null, updatedAt: time, unread: n, partial: false });
describe("chat current schema and mixed list", () => {
  it("rejects unknown/missing fields, legacy modes, malformed identities and duplicate keys", () => {
    const prefs = freshChatPreferences(); expect(parseChatPreferences(prefs)).toEqual(prefs);
    for (const v of [{...prefs, version:0}, {...prefs, mode:"simple"}, {...prefs, extra:1}, {...prefs, pinned:[`dm:${id(1)}`,`dm:${id(1)}`]}, {...prefs, lastChat:"space:bad"}]) expect(parseChatPreferences(v)).toBeNull();
    const { muted: _, ...missing } = prefs; expect(parseChatPreferences(missing)).toBeNull();
  });
  it("orders by explicit pin rank, then real message recency and stable typed identity", () => {
    const prefs = freshChatPreferences(); prefs.pinned = [row(1,1,true).key,row(2,2).key];
    expect(orderedChats([row(3,9),row(2,2),row(1,1,true)], prefs,"",false).map(r=>r.key)).toEqual([row(1,1,true).key,row(2,2).key,row(3,9).key]);
    expect(orderedChats([row(4,8,true),row(3,8)],freshChatPreferences(),"",false)[0].key).toBe(row(3,8).key);
  });
  it("archives without muting and searches only the supplied entitled preview", () => {
    const prefs = freshChatPreferences(); prefs.archived=[row(2,2,true).key];
    const rows=[row(1,1),row(2,2,true)]; expect(orderedChats(rows,prefs,"",true)).toHaveLength(1);
    expect(orderedChats(rows,prefs,"secret",false)).toHaveLength(0);
  });
  it("finds a person or a group by name or preview, case and accents aside", () => {
    const rows=[{...row(1,1),name:"\u0130rem Y\u0131ld\u0131z"},{...row(2,2,true),name:"Weekend",preview:"Ferry at s\u00e9ven"}];
    expect(orderedChats(rows,freshChatPreferences(),"irem",false).map(r=>r.key)).toEqual([rows[0].key]);
    expect(orderedChats(rows,freshChatPreferences(),"SEVEN",false).map(r=>r.key)).toEqual([rows[1].key]);
  });
  it("lists only archived chats that still exist, so an empty archive has no entry", () => {
    const prefs = freshChatPreferences(); const rows=[row(1,1),row(2,2,true)];
    expect(archivedChats(rows,prefs)).toEqual([]);
    prefs.archived=[row(2,2,true).key,row(9,9).key];
    expect(archivedChats(rows,prefs).map(r=>r.key)).toEqual([row(2,2,true).key]);
  });
  it("leaves locked chats out of the chats list and shows only them in the Locked view", () => {
    const prefs = freshChatPreferences();
    const rows = [row(1, 1), { ...row(2, 2), locked: true }, { ...row(3, 3, true), locked: true }];
    expect(orderedChats(rows, prefs, "", false).map(r => r.key)).toEqual([row(1, 1).key]);
    expect(orderedChats(rows, prefs, "", false, { lockedOnly: true }).map(r => r.key))
      .toEqual([row(3, 3, true).key, row(2, 2).key]);
    // The open session's key list wins over the row flag for the view's own rows.
    const keys = new Set<import("./chatModel").ChatKey>([row(2, 2).key]);
    expect(orderedChats(rows, prefs, "", false, { lockedOnly: true, lockedKeys: keys }).map(r => r.key))
      .toEqual([row(2, 2).key]);
  });
  it("badge labels cap and stay honest about unknown counts", () => {
    expect(badgeLabel({count:100,partial:false},"tr")).toBe("99+");
    expect(badgeLabel({count:0,partial:true},"en")).toBe("…");
    expect(badgeLabel({count:0,partial:false},"en")).toBeNull();
  });
  it("space badge respects mention levels, channel mute and room mute, independent of DND", () => {
    const spaces=[{spaceId:id(1),memberCount:120,onlineCount:null,unreadCount:9,mentionCount:2,mentionsPartial:false,lastActivityMs:null,
      channels:[{channelId:id(2),name:"chat",icon:null,isPrivate:false,mode:"read_write" as const,channelType:"text" as const,unreadCount:9,mentionCount:2,mentionsPartial:false,lastActivityMs:null,participants:[]}]}];
    expect(spaceNotificationCount(spaces,{...DEFAULT_NOTIFICATION_PREFERENCES,doNotDisturb:true},{},true).count).toBe(2);
    expect(spaceNotificationCount(spaces,DEFAULT_NOTIFICATION_PREFERENCES,{[id(1)]:"all"},true).count).toBe(9);
    expect(spaceNotificationCount(spaces,{...DEFAULT_NOTIFICATION_PREFERENCES,mutedChannels:[`${id(1)}/${id(2)}`]},{},true).count).toBe(0);
    expect(spaceNotificationCount(spaces,{...DEFAULT_NOTIFICATION_PREFERENCES,mutedSpaces:[id(1)]},{},true).count).toBe(0);
  });
});
describe("group preview reuse", () => {
  const held = { createOperationId: id(7), content: { kind: "available" } };
  it("reuses a held preview only at the same create and group revision", () => {
    expect(reusableGroupPreview(held, 4, { previewOperationId: id(7), revision: 4 })).toBe(held);
    // An edit of the newest message keeps the create id but moves the revision.
    expect(reusableGroupPreview(held, 4, { previewOperationId: id(7), revision: 5 })).toBeNull();
    expect(reusableGroupPreview(held, 4, { previewOperationId: id(8), revision: 4 })).toBeNull();
    expect(reusableGroupPreview(held, undefined, { previewOperationId: id(7), revision: 4 })).toBeNull();
    expect(reusableGroupPreview(undefined, 4, { previewOperationId: id(7), revision: 4 })).toBeNull();
    expect(reusableGroupPreview({ ...held, content: { kind: "unavailable" } }, 4, { previewOperationId: id(7), revision: 4 })).toBeNull();
  });
});
