import { expect, it } from "vitest";
import { inboxPageWindow, nextInboxOrder, nextInboxPage } from "./inboxOrder";

it("prepends fresh news without moving held rows on source resolution", () => {
  expect(nextInboxOrder(["a", "b"], ["new", "b", "a"])).toEqual(["new", "a", "b"]);
  expect(nextInboxOrder(["a", "b"], ["b", "a"])).toEqual(["a", "b"]);
  expect(nextInboxOrder(["a", "b"], ["b"])).toEqual(["b"]);
});

it("opens on the newest page and says whether older rows remain", () => {
  const rows = Array.from({ length: 45 }, (_, index) => index + 1);
  expect(inboxPageWindow(rows, 40)).toEqual({ rows: rows.slice(0, 40), more: true });
  expect(inboxPageWindow(rows, 80)).toEqual({ rows, more: false });
  expect(inboxPageWindow([], 40)).toEqual({ rows: [], more: false });
});

it("loads one page at a time and stops at the total", () => {
  expect(nextInboxPage(40, 45, 40)).toBe(45);
  expect(nextInboxPage(40, 500, 40)).toBe(80);
  expect(nextInboxPage(45, 45, 40)).toBe(45);
});
