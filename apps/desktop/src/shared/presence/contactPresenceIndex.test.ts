import { expect, it } from "vitest";
import type { ContactSnapshot } from "../../bridge/backend";
import { contactIndex, contactPresenceIndex } from "./contactPresenceStore";

it("indexes each immutable contact and presence array once, never scans per member", () => {
  let reads = 0;
  const contacts = Array.from({ length: 5_000 }, (_, i) => ({
    get accountId() { reads++; return String(i); }, state: "accepted",
  } as ContactSnapshot));
  const index = contactIndex(contacts);
  expect(reads).toBe(5_000);
  for (let i = 0; i < 5_000; i++) expect(contactIndex(contacts).get(String(i))).toBe(contacts[i]);
  expect(reads).toBe(5_000);
  const people = [{ accountId: "42", state: "offline" as const, hidden: true, lastSeenMs: null }];
  expect(contactPresenceIndex(people)).toBe(contactPresenceIndex(people));
  expect(contactPresenceIndex(people).get("42")).toBe(people[0]);
  expect(contactPresenceIndex([]).get("42")).toBeUndefined();
  expect(contactIndex([]).get("42")).toBeUndefined();
});
