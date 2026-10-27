import { expect, it } from "vitest";
import { nextInboxOrder } from "./inboxOrder";
it("prepends fresh news without moving held rows on source resolution", () => {
  expect(nextInboxOrder(["a", "b"], ["new", "b", "a"])).toEqual(["new", "a", "b"]);
  expect(nextInboxOrder(["a", "b"], ["b", "a"])).toEqual(["a", "b"]);
  expect(nextInboxOrder(["a", "b"], ["b"])).toEqual(["b"]);
});
