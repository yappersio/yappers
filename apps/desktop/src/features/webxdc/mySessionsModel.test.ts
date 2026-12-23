import { describe, expect, it } from "vitest";

import type { MyYappSession } from "../../bridge/myYappSessionsBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import { appendSessions, sessionChat, sessionJumpState, sessionWhere } from "./mySessionsModel";

const base: MyYappSession = {
  instance: "b".repeat(32), manifestName: "Chess", iconHash: null, createdBy: "a".repeat(64),
  place: { kind: "dm", peerAccountId: "a".repeat(64) }, messageId: "c".repeat(32), lastActivityMs: 5,
  isHost: false, hasUnseen: false, needsNewer: false,
};
const channel: MyYappSession = {
  ...base, instance: "d".repeat(32), messageId: "e".repeat(64),
  place: { kind: "channel", roomId: "1".repeat(64), channelId: "2".repeat(64), spaceName: "Busy Lounge",
    channelName: "general", appRoom: false },
};

describe("My Yapps sessions", () => {
  it("names where a session lives", () => {
    const copy = enCatalog.webxdc;
    expect(sessionWhere(base, copy, "Serhan")).toBe("with Serhan");
    expect(sessionWhere(base, copy, null)).toBeNull();
    expect(sessionWhere(channel, copy, null)).toBe("#general in Busy Lounge");
    expect(sessionWhere({
      ...channel, place: { ...channel.place, channelName: null } as MyYappSession["place"],
    }, copy, null)).toBe("in Busy Lounge");
    expect(sessionWhere({
      ...channel, place: { ...channel.place, channelName: "arena", appRoom: true } as MyYappSession["place"],
    }, copy, null)).toBe("arena room in Busy Lounge");
  });

  it("opens the chat and scrolls to the message that carries the Yapp", () => {
    expect(sessionChat(base, "Serhan")).toEqual({ kind: "dm", peerAccountId: "a".repeat(64), name: "Serhan" });
    expect(sessionChat(channel, null)).toMatchObject({ kind: "channel", roomId: "1".repeat(64), name: "general" });
    expect(sessionJumpState(base)).toEqual({ jumpToDeliveryId: "c".repeat(32) });
    expect(sessionJumpState(channel)).toEqual({ jumpToOperationId: "e".repeat(64) });
    expect(sessionJumpState({ ...channel, messageId: null })).toEqual({});
  });

  it("appends a page without showing an instance twice", () => {
    const held = [base];
    expect(appendSessions(held, [base, channel]).map((session) => session.instance))
      .toEqual([base.instance, channel.instance]);
  });
});
