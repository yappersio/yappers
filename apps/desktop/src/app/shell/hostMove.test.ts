import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { captureHostState, moveHost, restoreHostState, trackScrolling, type HostState } from "./hostMove";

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

/** A document that hands its scroll listener to the test, which fires scroll events at it. */
function documentWithScrolling() {
  const listeners: Array<(event: Event) => void> = [];
  const added: Array<{ type: string; options: unknown }> = [];
  trackScrolling({
    addEventListener: (type: string, listener: unknown, options: unknown) => {
      listeners.push(listener as (event: Event) => void);
      added.push({ type, options });
    },
  } as unknown as Document);
  return { added, fire: (target: unknown) => listeners.forEach((listener) => listener({ target } as unknown as Event)) };
}

/** A scrolling element stand-in: `scrollTo` moves it (its scroll event is the test's to fire); every offset read is counted. */
function scroller() {
  let top = 0;
  let left = 0;
  let reads = 0;
  let connected = true;
  const node = {
    nodeType: 1,
    get scrollTop() {
      reads += 1;
      return top;
    },
    get scrollLeft() {
      reads += 1;
      return left;
    },
    get isConnected() {
      return connected;
    },
  } as unknown as Element;
  return {
    node,
    scrollTo(nextTop: number, nextLeft: number) {
      top = nextTop;
      left = nextLeft;
    },
    leave() {
      connected = false;
    },
    reconnect() {
      connected = true;
    },
    reads: () => reads,
  };
}

/** The module keeps its records between tests: scroll an element back to its origin. */
function retire(fire: (target: unknown) => void) {
  return (element: ReturnType<typeof scroller>) => {
    element.scrollTo(0, 0);
    fire(element.node);
  };
}

/** A host that holds exactly these elements. */
function hostHolding(...held: Array<{ node: Element }>): HTMLElement {
  const members = new Set<unknown>(held.map((entry) => entry.node));
  return { ownerDocument: { activeElement: null }, contains: (node: unknown) => members.has(node) } as unknown as HTMLElement;
}

describe("host moves", () => {
  let previousElement: unknown;
  beforeEach(() => {
    previousElement = (globalThis as { HTMLElement?: unknown }).HTMLElement;
    (globalThis as { HTMLElement?: unknown }).HTMLElement = FakeElement;
  });
  afterEach(() => {
    (globalThis as { HTMLElement?: unknown }).HTMLElement = previousElement;
  });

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

  it("captures the focused element inside the host, and the scrolled elements the scroll events reported", () => {
    const { fire } = documentWithScrolling();
    const scrolledA = scroller();
    const scrolledB = scroller();
    const atOrigin = scroller();
    const outside = scroller();
    const focused = new FakeElement();
    try {
      scrolledA.scrollTo(40, 0);
      scrolledB.scrollTo(0, 12);
      outside.scrollTo(7, 7);
      for (const element of [scrolledA, scrolledB, atOrigin, outside]) fire(element.node);
      const inHost = {
        ownerDocument: { activeElement: focused },
        contains: (element: unknown) => [scrolledA.node, scrolledB.node, atOrigin.node, focused].includes(element as never),
      } as unknown as HTMLElement;

      const state = captureHostState(inHost);
      expect(state.scrolls).toEqual([
        [scrolledA.node, 40, 0],
        [scrolledB.node, 0, 12],
      ]);
      expect(state.focus).toBe(focused);

      // The active element exists but has left this host: no focus to restore.
      const outsideHost = {
        ownerDocument: { activeElement: focused },
        contains: () => false,
      } as unknown as HTMLElement;
      expect(captureHostState(outsideHost)).toEqual({ focus: null, scrolls: [] });
    } finally {
      [scrolledA, scrolledB, outside].forEach(retire(fire));
    }
  });

  it("forgets an element that scrolled back to its origin, or left the document", () => {
    const { fire } = documentWithScrolling();
    const back = scroller();
    const gone = scroller();
    const kept = scroller();
    try {
      for (const element of [back, gone, kept]) {
        element.scrollTo(30, 0);
        fire(element.node);
      }
      back.scrollTo(0, 0);
      fire(back.node);
      gone.leave();
      expect(captureHostState(hostHolding(back, gone, kept)).scrolls).toEqual([[kept.node, 30, 0]]);
    } finally {
      retire(fire)(kept);
    }
  });

  it("reads no layout when it parks a host: the offsets are the scroll events' own", () => {
    const { fire } = documentWithScrolling();
    const element = scroller();
    try {
      element.scrollTo(300, 0);
      fire(element.node);
      const reads = element.reads();
      captureHostState(hostHolding(element));
      captureHostState(hostHolding(element));
      expect(element.reads()).toBe(reads);
    } finally {
      retire(fire)(element);
    }
  });

  it("records new scrolls after the same element reconnects, once and without reading layout", () => {
    const { fire } = documentWithScrolling();
    const element = scroller();
    const holding = hostHolding(element);
    try {
      element.scrollTo(40, 0);
      fire(element.node);
      expect(captureHostState(holding).scrolls).toEqual([[element.node, 40, 0]]);

      element.leave();
      expect(captureHostState(holding).scrolls).toEqual([]);
      element.reconnect();
      element.scrollTo(80, 12);
      fire(element.node);
      fire(element.node);
      const reads = element.reads();
      expect(captureHostState(holding).scrolls).toEqual([[element.node, 80, 12]]);
      expect(captureHostState(holding).scrolls).toEqual([[element.node, 80, 12]]);
      expect(element.reads()).toBe(reads);

      element.scrollTo(0, 0);
      fire(element.node);
      expect(captureHostState(holding).scrolls).toEqual([]);
      element.scrollTo(15, 3);
      fire(element.node);
      expect(captureHostState(holding).scrolls).toEqual([[element.node, 15, 3]]);
    } finally {
      retire(fire)(element);
    }
  });

  it("listens to scroll in the capture phase, where an element's non-bubbling event is seen, and ignores the document's own", () => {
    const { added, fire } = documentWithScrolling();
    expect(added).toEqual([{ type: "scroll", options: { capture: true, passive: true } }]);
    const element = scroller();
    try {
      element.scrollTo(80, 0);
      fire({ nodeType: 9, scrollTop: 500, scrollLeft: 0 } as never);
      fire(null as never);
      expect(captureHostState(hostHolding(element)).scrolls).toEqual([]);
      fire(element.node);
      expect(captureHostState(hostHolding(element)).scrolls).toEqual([[element.node, 80, 0]]);
    } finally {
      retire(fire)(element);
    }
  });
});
