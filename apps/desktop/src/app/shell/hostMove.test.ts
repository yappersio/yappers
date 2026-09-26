import { describe, expect, it, vi } from "vitest";

import { captureHostState, moveHost, restoreHostState, type HostState } from "./hostMove";

function parent(moveBefore?: (node: Node, child: Node | null) => void) {
  return { isConnected: true, moveBefore, append: vi.fn() } as unknown as HTMLElement & {
    append: ReturnType<typeof vi.fn>;
  };
}

const host = { isConnected: true } as unknown as HTMLElement;

// This tier runs without jsdom, so `HTMLElement` is not a global; `captureHostState`
// tests its active element with `instanceof HTMLElement`, so a stand-in class is
// installed as the global for the run and put back after.
class FakeElement {
  scrollTop = 0;
  scrollLeft = 0;
}

describe("host moves", () => {
  it("moves with moveBefore between connected places, else inserts", () => {
    const moveBefore = vi.fn();
    const connected = parent(moveBefore);
    moveHost(connected, host);
    expect(moveBefore).toHaveBeenCalledWith(host, null);
    expect(connected.append).not.toHaveBeenCalled();

    const legacy = parent();
    moveHost(legacy, host);
    expect(legacy.append).toHaveBeenCalledWith(host);

    const refusing = parent(() => {
      throw new Error("HierarchyRequestError");
    });
    moveHost(refusing, host);
    expect(refusing.append).toHaveBeenCalledWith(host);
  });

  it("restores scroll offsets of elements still connected, then the focus", () => {
    const kept = { isConnected: true, scrollTop: 0, scrollLeft: 0 };
    const gone = { isConnected: false, scrollTop: 0, scrollLeft: 0 };
    const focus = vi.fn();
    const focused = { isConnected: true, ownerDocument: { activeElement: null }, focus };
    const state = {
      focus: focused,
      scrolls: [
        [kept, 40, 8],
        [gone, 12, 0],
      ],
    } as unknown as HostState;
    restoreHostState(state);
    expect(kept).toMatchObject({ scrollTop: 40, scrollLeft: 8 });
    expect(gone.scrollTop).toBe(0);
    expect(focus).toHaveBeenCalledWith({ preventScroll: true });
  });

  it("captures scrolled descendants and the focused element inside the host", () => {
    const previous = (globalThis as { HTMLElement?: unknown }).HTMLElement;
    (globalThis as { HTMLElement?: unknown }).HTMLElement = FakeElement;
    try {
      const scrolledA = Object.assign(new FakeElement(), { scrollTop: 40, scrollLeft: 0 });
      const scrolledB = Object.assign(new FakeElement(), { scrollTop: 0, scrollLeft: 12 });
      const atOrigin = new FakeElement();
      const focused = new FakeElement();
      const inHost = {
        ownerDocument: { activeElement: focused },
        querySelectorAll: () => [scrolledA, scrolledB, atOrigin],
        contains: (element: unknown) => element === focused,
      } as unknown as HTMLElement;

      const state = captureHostState(inHost);
      expect(state.scrolls).toEqual([
        [scrolledA, 40, 0],
        [scrolledB, 0, 12],
      ]);
      expect(state.focus).toBe(focused);

      // The active element exists but has left this host: no focus to restore.
      const outsideHost = {
        ownerDocument: { activeElement: focused },
        querySelectorAll: () => [],
        contains: () => false,
      } as unknown as HTMLElement;
      expect(captureHostState(outsideHost).focus).toBeNull();
    } finally {
      (globalThis as { HTMLElement?: unknown }).HTMLElement = previous;
    }
  });
});
