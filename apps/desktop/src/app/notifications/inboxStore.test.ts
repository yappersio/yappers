import { afterEach, expect, it, vi } from "vitest";
const db = vi.hoisted(() => ({ read: vi.fn(), write: vi.fn(), clear: vi.fn() }));
vi.mock("./deviceInboxDatabase", () => ({
  readDeviceInbox: db.read,
  writeDeviceInbox: db.write,
  clearDeviceInbox: db.clear,
}));
import {
  activateInbox,
  addInboxEvent,
  discardInbox,
  flushInboxWrites,
  inboxStore,
  rememberInboxObservation,
} from "./inboxStore";
afterEach(async () => {
  await activateInbox(null);
  vi.clearAllMocks();
});
it("a failed read blocks every write in that session", async () => {
  db.read.mockRejectedValueOnce(new Error("blocked"));
  await activateInbox("a");
  rememberInboxObservation("baseline", "never overwrite");
  expect(
    await addInboxEvent("a", {
      id: "x",
      kind: "updateAvailable",
      at: 1,
      actor: "",
      context: "",
      source: { type: "status", key: "x", route: "/settings/about" },
      ext: {},
    }),
  ).toBe(false);
  await flushInboxWrites();
  expect(db.write).not.toHaveBeenCalled();
  expect(inboxStore.getState().document.items).toEqual([]);
  expect(inboxStore.getState().readFailed).toBe(true);
});
it("lifecycle erasure rejects stale producers and clears only the ended account", async () => {
  db.read.mockResolvedValue(undefined);
  await activateInbox("a");
  await discardInbox("a");
  rememberInboxObservation("after", "ignored");
  await flushInboxWrites();
  expect(db.clear).toHaveBeenCalledWith("a");
  expect(db.write).not.toHaveBeenCalled();
});
