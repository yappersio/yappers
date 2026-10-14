import { describe, expect, it } from "vitest";
import { badgeLabel, chatNotificationCount, freshChatPreferences, orderedChats, parseChatPreferences, spaceNotificationCount, type ChatRow } from "./chatModel";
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
    expect(orderedChats([row(3,9),row(2,2),row(1,1,true)], prefs,"","en",false).map(r=>r.key)).toEqual([row(1,1,true).key,row(2,2).key,row(3,9).key]);
    expect(orderedChats([row(4,8,true),row(3,8)],freshChatPreferences(),"","tr",false)[0].key).toBe(row(3,8).key);
  });
  it("archives without muting and searches only the supplied entitled preview", () => {
    const prefs = freshChatPreferences(); prefs.archived=[row(2,2,true).key];
    const rows=[row(1,1),row(2,2,true)]; expect(orderedChats(rows,prefs,"","en",true)).toHaveLength(1);
    expect(chatNotificationCount(rows,prefs,[]).count).toBe(3);
    expect(orderedChats(rows,prefs,"secret","en",false)).toHaveLength(0);
  });
  it("mute suppresses its count while unknown counts and caps remain honest", () => {
    const prefs=freshChatPreferences(); prefs.muted=[row(1,1).key];
    expect(chatNotificationCount([row(1,1),row(2,2,true)],prefs,[id(2)])).toEqual({count:0,partial:false});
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
