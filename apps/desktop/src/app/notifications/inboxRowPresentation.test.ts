import { expect, it } from "vitest";
import { inboxTitleParts, type InboxKind } from "./inboxRegistry";
import {
  callBackVideo, inboxMetaLine, inboxRelativeTime, inboxRemovalNeighbour, inboxRowActions,
} from "./inboxRowPresentation";

it("returns title parts without finding a name inside static text or action words", () => {
  expect(inboxTitleParts("spaceInvite", "en", "you")).toEqual({
    before: "", actor: "you", after: " invited you", text: "you invited you",
  });
  expect(inboxTitleParts("joinApproved", "en", "Your").actor).toBe("");
  expect(inboxTitleParts("reportReceived", "en", "private actor").actor).toBe("");
  expect(inboxTitleParts("mention", "en", "new", 3).actor).toBe("");
});

it("keeps the complete long name and action in pure title parts", () => {
  const actor = "\u015eule \u0130rem Y\u0131lmaz \u00d6zt\u00fcrk ve Tasar\u0131m Toplulu\u011fu";
  const parts = inboxTitleParts("spaceInvite", "tr", actor);
  expect(parts.actor).toBe(actor);
  expect(parts.after).toBe(" seni davet etti");
  expect(parts.text).toBe(`${actor} seni davet etti`);
});

it.each([
  ["friendRequest", "friend", "check", "Accept", "Decline"],
  ["joinRequest", "join", "check", "Approve", "Decline"],
  ["buddyPicked", "buddy", "check", "Add back", "Not now"],
  ["missedCall", "call", "phone", "Call back", undefined],
  ["backupStale", "recheck", "shield", "Re-check", undefined],
  ["spaceInvite", "invite", "arrow", "Open", undefined],
  ["reportReceived", "report", "arrow", "Open", undefined],
] as const)("maps %s to its action icons and wording", (kind, action, icon, label, secondary) => {
  const result = inboxRowActions(kind, null, "en");
  expect(result.action).toBe(action);
  expect(result.primary).toEqual({ icon, label });
  expect(result.secondary?.label).toBe(secondary);
  if (secondary) expect(result.secondary?.icon).toBe("close");
  expect(inboxRowActions(kind, "handled", "en").primary).toBeUndefined();
});

it("calls back a missed video call as a video call and says so", () => {
  expect(inboxRowActions("missedCall", null, "en", true).primary)
    .toEqual({ icon: "video", label: "Video call back" });
  expect(inboxRowActions("missedCall", null, "tr", true).primary?.label)
    .toBe("Görüntülü geri ara");
  expect(callBackVideo(true, true)).toBe(true);
  expect(callBackVideo(true, false)).toBe(false);
});

it("localizes actions and leaves informational rows without controls", () => {
  expect(inboxRowActions("buddyPicked", null, "tr").primary?.label).toBe("Ekle");
  expect(inboxRowActions("buddyPicked", null, "tr").secondary?.label).toBe("Şimdi değil");
  for (const kind of ["mention", "reply", "friendAccepted", "roleChanged"] as InboxKind[]) {
    const result = inboxRowActions(kind, null, "en");
    expect(result.primary).toBeUndefined();
    expect(result.secondary).toBeUndefined();
  }
});

it("keeps action outcomes but renders elsewhere-read news with its time", () => {
  expect(inboxMetaLine("Tokyo", "accepted", "Now", "en")).toEqual([
    { kind: "context", text: "Tokyo" }, { kind: "outcome", text: "Accepted" },
  ]);
  expect(inboxMetaLine("", "read", "Now", "en")).toEqual([
    { kind: "time", text: "Now" },
  ]);
  expect(inboxMetaLine("Tokyo \u00b7 #general", "read", "Now", "en")).toEqual([
    { kind: "context", text: "Tokyo \u00b7 #general" }, { kind: "time", text: "Now" },
  ]);
  expect(inboxMetaLine("Tokyo", null, "Now", "en")).toEqual([
    { kind: "context", text: "Tokyo" }, { kind: "time", text: "Now" },
  ]);
  expect(inboxMetaLine("", null, "Şimdi", "tr")).toEqual([{ kind: "time", text: "Şimdi" }]);
});

it("uses the next row after removal, or the previous row at the end", () => {
  const rows = ["first", "middle", "last"];
  expect(inboxRemovalNeighbour(rows, 0)).toBe("middle");
  expect(inboxRemovalNeighbour(rows, 1)).toBe("last");
  expect(inboxRemovalNeighbour(rows, 2)).toBe("middle");
  expect(inboxRemovalNeighbour(["only"], 0)).toBeUndefined();
});

it("formats relative time boundaries and clamps clock skew to now", () => {
  expect(inboxRelativeTime(2, 1, "en", "en-US")).toBe("Now");
  expect(inboxRelativeTime(0, 0, "tr", "tr-TR")).toBe("Şimdi");
  expect(inboxRelativeTime(0, 60_000, "en", "en-US")).toBe("1 min. ago");
  expect(inboxRelativeTime(0, 3_600_000, "en", "en-US")).toBe("1 hr. ago");
});
