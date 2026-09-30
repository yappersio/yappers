import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { uiSound } from "../../../app/sounds/uiSounds";
import { toast, toastStore } from "./toast";
import { EMPTY_DECK, type ToastTone } from "./toastQueue";

vi.mock("../../../app/sounds/uiSounds", () => ({ uiSound: vi.fn() }));

const heard = () => vi.mocked(uiSound).mock.calls.map((call) => call[0]);

beforeEach(() => {
  vi.useFakeTimers();
  // The toast service schedules its expiry on the window.
  vi.stubGlobal("window", { setTimeout: globalThis.setTimeout, clearTimeout: globalThis.clearTimeout });
  vi.mocked(uiSound).mockClear();
});

afterEach(() => {
  toastStore.setState(EMPTY_DECK, true);
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("the interface sounds of toasts", () => {
  it("hears an error toast as an error and a success toast as a success", () => {
    toast.show({ tone: "danger", title: "That did not work" });
    toast.show({ tone: "positive", title: "Saved" });
    expect(heard()).toEqual(["errorToast", "successToast"]);
  });

  it("is silent for the tones that only inform: info, warning and progress", () => {
    for (const tone of ["info", "warning", "progress"] as ToastTone[]) {
      toast.show({ tone, title: tone });
    }
    expect(heard()).toEqual([]);
  });

  it("hears a progress toast settle into its outcome, once", () => {
    const id = toast.show({ tone: "progress", title: "Working" });
    expect(heard()).toEqual([]);
    toast.update(id, { tone: "positive", title: "Done" });
    expect(heard()).toEqual(["successToast"]);
    // The same tone again, with other words, is not a new outcome.
    toast.update(id, { title: "Done, really" });
    toast.update(id, { tone: "positive" });
    expect(heard()).toEqual(["successToast"]);
    toast.update(id, { tone: "danger", title: "Or not" });
    expect(heard()).toEqual(["successToast", "errorToast"]);
  });

  it("does not hear a refresh with the same tone, as a notice's toast gets on every render", () => {
    const id = toast.show({ tone: "warning", title: "Degraded", dedupeKey: "notice" });
    for (let render = 0; render < 3; render += 1) {
      toast.update(id, { tone: "warning", title: "Degraded", dedupeKey: "notice" });
    }
    expect(heard()).toEqual([]);
  });

  it("hears a toast that settles a promise by its outcome", async () => {
    toast.promise(Promise.resolve(1), {
      pending: { title: "Saving" },
      success: { title: "Saved" },
      error: { title: "Failed" },
    });
    toast.promise(Promise.reject(new Error("no")), {
      pending: { title: "Saving" },
      success: { title: "Saved" },
      error: { title: "Failed" },
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(heard()).toEqual(["successToast", "errorToast"]);
  });
});
