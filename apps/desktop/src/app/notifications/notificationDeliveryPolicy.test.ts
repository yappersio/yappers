import { expect, it } from "vitest";
import { deliveredNotice, playsLocalNotificationSound } from "./notificationDeliveryPolicy";
import { directNotice, type NotificationCopy } from "./notificationText";
it("leaves background mobile message sounds to the OS channel exactly once", () => {
  for (const android of [true, false]) {
    const state = { mobile: true, android, visible: false, osEnabled: true };
    expect(playsLocalNotificationSound("message", state)).toBe(false);
    expect(playsLocalNotificationSound("friendRequest", state)).toBe(false);
    expect(playsLocalNotificationSound("voiceJoin", state)).toBe(true);
    expect(playsLocalNotificationSound("message", { ...state, osEnabled: false })).toBe(true);
  }
  expect(playsLocalNotificationSound("message", {
    mobile: true, android: true, visible: true, osEnabled: true,
  })).toBe(true);
});
it("keeps master's content-off wording and only masks while locked, retaining mobile targets", () => {
  const copy = { newMessage: "New message", lockedTitle: "Yappers", lockedBody: "New activity" } as NotificationCopy;
  const notice = { ...directNotice(copy, { sender: "Aiko", text: "secret", showContent: false }),
    target: { kind: "direct" as const, peerAccountId: "aiko" } };
  const attention = { locked: false, windowFocused: false, open: null };
  expect(deliveredNotice(attention, notice, copy, true)).toEqual(notice);
  expect(deliveredNotice({ ...attention, locked: true }, notice, copy, true)).toEqual({
    title: "Yappers", body: "New activity", target: notice.target,
  });
  expect(deliveredNotice({ ...attention, locked: true }, notice, copy, false).target).toBeUndefined();
});
