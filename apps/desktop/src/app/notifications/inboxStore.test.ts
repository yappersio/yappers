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
  acknowledgeInbox,
  markInboxUnread,
  removeInboxItem,
  recordInboxOutcome,
} from "./inboxStore";
import { inboxUnread, type InboxEvent } from "./inboxModel";
afterEach(async () => {
  await activateInbox(null);
  await flushInboxWrites();
  vi.clearAllMocks();
  vi.useRealTimers();
});

const menuEvent = (id: string): InboxEvent => ({
  id, kind: "mention", at: Date.now(), actor: "Aiko", context: "Tokyo Crew",
  source: { type: "channel", space: "s", channel: "c", message: id, createdAt: Date.now() },
  ext: {},
});

it.each([null, "other-account"])("teardown or a switch to %s frees the trigger", async (next) => {
  await activateInbox("owner");
  const trigger = {} as HTMLElement;
  inboxStore.setState({ open: true, opener: trigger });
  expect(inboxStore.getState().opener).toBe(trigger);
  const teardown = activateInbox(next);
  expect(inboxStore.getState().opener).toBeNull();
  expect(inboxStore.getState().open).toBe(false);
  await teardown;
});

it("the context menu marks resolved news unread without reversing its source outcome", async () => {
  db.read.mockResolvedValueOnce(undefined);
  await activateInbox("menu-owner");
  await addInboxEvent("menu-owner", menuEvent("read-item"));
  recordInboxOutcome("read-item", "read");
  markInboxUnread("read-item");
  expect(inboxUnread(inboxStore.getState().document.items[0])).toBe(true);
  expect(inboxStore.getState().document.items[0].outcome).toBe("read");
  await flushInboxWrites();
  const saved = db.write.mock.calls.at(-1)![1];
  db.read.mockResolvedValueOnce(saved);
  await activateInbox("menu-owner");
  expect(inboxUnread(inboxStore.getState().document.items[0])).toBe(true);
  acknowledgeInbox("read-item");
  expect(inboxUnread(inboxStore.getState().document.items[0])).toBe(false);
});

it("removed coalesced rows stay removed after recovery", async () => {
  db.read.mockResolvedValueOnce(undefined);
  await activateInbox("menu-owner");
  await addInboxEvent("menu-owner", menuEvent("first"));
  await addInboxEvent("menu-owner", menuEvent("second"));
  expect(inboxStore.getState().document.items[0].count).toBe(2);
  removeInboxItem("first");
  expect(inboxStore.getState().document.items).toEqual([]);
  await flushInboxWrites();
  const saved = db.write.mock.calls.at(-1)![1];
  db.read.mockResolvedValueOnce(saved);
  await activateInbox("menu-owner");
  expect(await addInboxEvent("menu-owner", menuEvent("first"))).toBe(false);
  expect(await addInboxEvent("menu-owner", menuEvent("second"))).toBe(false);
  expect(await addInboxEvent("menu-owner", menuEvent("new-event"))).toBe(true);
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

it.each(["rejects", "times out"])(
  "broken inbox %s without silencing OS delivery or writing",
  async (failure) => {
    vi.useFakeTimers();
    let finish: (value: unknown) => void = () => {};
    db.read.mockImplementationOnce(() =>
      failure === "rejects"
        ? Promise.reject(new Error("blocked"))
        : new Promise((resolve) => {
            finish = resolve;
          }),
    );
    const { installInboxDelivery, publishInboxEvent } = await import("./inboxPublisher");
    const sink = vi.fn();
    const stop = installInboxDelivery(sink);
    const ready = activateInbox("broken");
    publishInboxEvent(
      "broken",
      {
        id: "live",
        kind: "mention",
        at: Date.now(),
        actor: "Aiko",
        context: "general",
        source: { type: "channel", space: "s", channel: "c", message: "m", createdAt: Date.now() },
        ext: {},
      },
      { toast: true, sound: "mention" },
    );
    if (failure === "times out") {
      await vi.advanceTimersByTimeAsync(4999);
      expect(sink).not.toHaveBeenCalled();
      await vi.advanceTimersByTimeAsync(1);
    } else await vi.advanceTimersByTimeAsync(0);
    await ready;
    expect(sink).toHaveBeenCalledTimes(1);
    expect(inboxStore.getState().readFailed).toBe(true);
    finish({ version: 1, items: [] });
    await vi.advanceTimersByTimeAsync(500);
    await flushInboxWrites();
    expect(inboxStore.getState().document.items).toEqual([]);
    expect(db.write).not.toHaveBeenCalled();
    stop();
  },
  // The first dynamic import of the publisher compiles it, which can pass the 5 s default
  // while the rest of the suite runs.
  30_000,
);
