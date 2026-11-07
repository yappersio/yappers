import { describe, expect, it, vi } from "vitest";

import { confirmInitialFocus, createConfirmQueue, typedTextMatches } from "./confirmQueue";
import { confirmQueue, requestConfirm } from "./useConfirm";

const request = (title: string) => ({
  title,
  description: "Everyone in the channel loses it.",
  confirmLabel: "Delete message",
});

describe("confirmation queue", () => {
  it("never skips a password confirmation with Shift", async () => {
    const action = vi.fn(async () => ({ ok: true as const }));
    const result = requestConfirm({ ...request("Show recovery words"), action,
      password: { label: "Password", revealLabel: "Show password" }, allowShiftSkip: true }, { shiftKey: true });
    expect(action).not.toHaveBeenCalled();
    expect(confirmQueue.size()).toBe(1);
    confirmQueue.drain();
    await expect(result).resolves.toEqual({ status: "cancelled" });
  });
  it("shows requests first in, first out and resolves each once", async () => {
    const queue = createConfirmQueue();
    const first = queue.enqueue(request("Delete this message?"));
    const second = queue.enqueue(request("Leave this Space?"));
    expect(queue.size()).toBe(2);
    const head = queue.head()!;
    expect(head.request.title).toBe("Delete this message?");
    queue.settle(head.id, { status: "confirmed" });
    queue.settle(head.id, { status: "cancelled" });
    expect(queue.head()!.request.title).toBe("Leave this Space?");
    queue.settle(queue.head()!.id, { status: "cancelled" });
    await expect(first).resolves.toEqual({ status: "confirmed" });
    await expect(second).resolves.toEqual({ status: "cancelled" });
    expect(queue.head()).toBeNull();
  });

  it("ignores a settle for anything but the head", async () => {
    const queue = createConfirmQueue();
    const first = queue.enqueue(request("A?"));
    queue.enqueue(request("B?"));
    queue.settle(queue.head()!.id + 1, { status: "confirmed" });
    expect(queue.head()!.request.title).toBe("A?");
    queue.settle(queue.head()!.id, { status: "invalidated" });
    await expect(first).resolves.toEqual({ status: "invalidated" });
  });

  it("resolves every waiting request cancelled when the host goes away, and never rejects", async () => {
    const queue = createConfirmQueue();
    const listener = vi.fn();
    queue.subscribe(listener);
    const results = [queue.enqueue(request("A?")), queue.enqueue(request("B?"))];
    queue.drain();
    await expect(Promise.all(results)).resolves.toEqual([{ status: "cancelled" }, { status: "cancelled" }]);
    expect(queue.size()).toBe(0);
    expect(listener).toHaveBeenCalledTimes(3);
  });

  it("compares type-to-confirm text NFC-normalised and case-sensitively", () => {
    expect(typedTextMatches("S\u0327ule", "\u015eule")).toBe(true);
    expect(typedTextMatches("\u015fule", "\u015eule")).toBe(false);
    expect(typedTextMatches("Laptop ", "Laptop")).toBe(false);
  });

  it("focuses Cancel for danger and Confirm for neutral unless asked", () => {
    expect(confirmInitialFocus({ tone: "danger" })).toBe("cancel");
    expect(confirmInitialFocus({})).toBe("confirm");
    expect(confirmInitialFocus({ tone: "danger", initialFocus: "confirm" })).toBe("confirm");
  });
});
