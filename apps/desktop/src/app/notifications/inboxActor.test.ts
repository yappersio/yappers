import { expect, it } from "vitest";
import { inboxActorName, inboxActorPeer, inboxContactName } from "./inboxActor";
import { contact, ALICE } from "./notificationFixtures";
import { diffContactRequests } from "./inboxSourceDiffs";
import { inboxCopy } from "./inboxCopy";

it("uses contact profiles for friends and member names for pending contacts without an id fallback", () => {
  const members = new Map([[ALICE, "Şule İrem Yılmaz Öztürk"]]);
  expect(inboxContactName(contact(), members)).toBe("Alice");
  expect(inboxContactName(contact({ state: "pending", profile: null }), members)).toBe("Şule İrem Yılmaz Öztürk");
  expect(inboxContactName(contact({ profile: null }), new Map())).toBe("");
});

it("filters previously persisted raw and shortened ids and localizes the missing-name fallback", () => {
  expect(inboxActorName(ALICE)).toBe("");
  expect(inboxActorName("af64223…2e24c")).toBe("");
  expect(inboxActorName("  Şule İrem  ")).toBe("Şule İrem");
  expect(inboxCopy("en").unknownActor).toBe("Unknown person");
  expect(inboxCopy("tr").unknownActor).toBe("Bilinmeyen kişi");
});

it("keeps the friend's name and identity through accepted status events, including old persisted events", () => {
  const accepted = contact({ requestId: "request-out" });
  const names = new Map([[ALICE, inboxContactName(accepted, new Map())]]);
  const event = diffContactRequests(null, [accepted], [{ peer: ALICE, requestId: "request-out" }], names, 1)[0];
  expect(event.actor).toBe("Alice");
  expect(inboxActorPeer(event)).toBe(ALICE);
  expect(inboxActorPeer({ ...event, id: "other-event", ext: { actorId: ALICE } })).toBe(ALICE);
});
