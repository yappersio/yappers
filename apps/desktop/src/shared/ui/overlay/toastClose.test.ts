import { afterEach, describe, expect, it, vi } from "vitest";

import { dismissToastByUser, toast, toastStore } from "./toast";
import { EMPTY_DECK } from "./toastQueue";

// The deck's timer is the window's; this test runs without a page.
vi.stubGlobal("window", { setTimeout: () => 0, clearTimeout: () => undefined });
afterEach(() => toastStore.setState(EMPTY_DECK, true));

describe("a request's toast", () => {
  it("hears its No only when the person closes it, never when the app dismisses it", () => {
    const onClose = vi.fn();
    const onDismiss = vi.fn();
    const closed = toast.show({ tone: "info", title: "Asks to draw", closeLabel: "Decline", onClose, onDismiss });
    dismissToastByUser(closed);
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(onDismiss).toHaveBeenCalledTimes(1);

    const answered = toast.show({ tone: "info", title: "Asks to draw", onClose });
    toast.dismiss(answered);
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
