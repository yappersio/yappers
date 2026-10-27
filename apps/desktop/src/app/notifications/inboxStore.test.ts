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
  vi.useRealTimers();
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
);
