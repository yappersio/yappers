import { describe, expect, it } from "vitest";

import { parseMyYappSession, parseMyYappSessionsPage } from "./myYappSessionsBridge";

const PEER = "a".repeat(64);
const INSTANCE = "b".repeat(32);

const DM = {
  instance: INSTANCE, manifestName: "Chess", iconHash: null, createdBy: PEER,
  place: { kind: "dm", peerAccountId: PEER }, messageId: "c".repeat(32), lastActivityMs: 5,
  isHost: false, hasUnseen: true, needsNewer: false,
};
const CHANNEL = {
  ...DM,
  place: { kind: "channel", roomId: "d".repeat(64), channelId: "e".repeat(64), spaceName: "Busy Lounge",
    channelName: "general", appRoom: false },
  messageId: "f".repeat(64),
};

describe("My Yapps sessions over the bridge", () => {
  it("reads a DM session, a channel session and the cursor", () => {
    const page = parseMyYappSessionsPage({ sessions: [DM, CHANNEL], next: `5:${INSTANCE}` });
    expect(page.sessions.map((session) => session.place.kind)).toEqual(["dm", "channel"]);
    expect(page.next).toBe(`5:${INSTANCE}`);
    expect(parseMyYappSessionsPage({ sessions: [], next: null }).next).toBeNull();
  });

  it("reads an app room, which has no message to scroll to", () => {
    const room = parseMyYappSession({
      ...CHANNEL, messageId: null,
      place: { ...CHANNEL.place, channelName: "arena", appRoom: true },
    });
    expect(room.messageId).toBeNull();
  });

  it("refuses an unknown field, place, cursor or malformed instance", () => {
    expect(() => parseMyYappSession({ ...DM, path: "C:/x" })).toThrow();
    expect(() => parseMyYappSession({ ...DM, place: { kind: "web" } })).toThrow();
    expect(() => parseMyYappSession({ ...DM, instance: "../x" })).toThrow();
    expect(() => parseMyYappSession({ ...DM, hasUnseen: "yes" })).toThrow();
    expect(() => parseMyYappSessionsPage({ sessions: [], next: "../x" })).toThrow();
    expect(() => parseMyYappSessionsPage({ sessions: [DM], next: 5 })).toThrow();
  });
});
