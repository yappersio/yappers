import { expect, it } from "vitest";
import { resolveInboxActor, inboxActorPeer } from "./inboxActor";
import { contactKnownName } from "../../features/people/personName";
import { contact, ALICE } from "./notificationFixtures";
import { diffContactRequests } from "./inboxSourceDiffs";
import type { InboxEvent } from "./inboxModel";

const event = (actor = "Persisted name"): InboxEvent => ({
  id: "event", kind: "friendRequest", at: 1, actor, context: "",
  source: { type: "friend", peer: ALICE, requestId: "request" }, ext: {},
});

it("resolves friends from their profile and other contacts from member names", () => {
  const members = new Map([[ALICE, "Member name"]]);
  expect(resolveInboxActor(event(), new Map([[ALICE, contact()]]), members).name)
    .toBe("Alice");
  const pending = contact({ state: "pending", profile: null });
  expect(resolveInboxActor(event(), new Map([[ALICE, pending]]), members).name)
    .toBe("Member name");
  expect(contactKnownName(pending, new Map())).toBe("");
});

it("resolves member, persisted and missing names without applying a directory fallback", () => {
  expect(resolveInboxActor(event(), new Map(), new Map([[ALICE, "Member"]])).name)
    .toBe("Member");
  expect(resolveInboxActor(event(), new Map(), new Map()).name).toBe("Persisted name");
  expect(resolveInboxActor(event("  "), new Map(), new Map()).name).toBe("");
  // A legitimate name is not reinterpreted as a legacy id by a compatibility filter.
  expect(resolveInboxActor(event(ALICE), new Map(), new Map()).name).toBe(ALICE);
});

it("emits friend-accepted identity explicitly and never parses identities from event ids", () => {
  const accepted = contact({ requestId: "request-out" });
  const names = new Map([[ALICE, "Alice"]]);
  const [item] = diffContactRequests(
    null, [accepted], [{ peer: ALICE, requestId: "request-out" }], names, 1,
  );
  expect(item.actor).toBe("Alice");
  expect(item.ext.actorId).toBe(ALICE);
  expect(inboxActorPeer(item)).toBe(ALICE);
  expect(inboxActorPeer({ ...item, ext: {} })).toBeUndefined();
  expect(resolveInboxActor(item, new Map([[ALICE, accepted]]), new Map()).name)
    .toBe("Alice");
});
