// The phone's long press on a message: it opens the message's menu (a `contextmenu` dispatched
// from the row) after the shared hold time, and a move, a scroll, a release or an interactive
// child cancels it. The hook is called through a server render (no DOM), its handlers driven with
// plain events under fake timers.

import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../shared/platform/mobileRuntime", () => ({ isMobileRuntime: () => true }));
vi.mock("./mobileHaptic", () => ({ mobileHaptic: vi.fn() }));

import { LONG_PRESS_MS, LONG_PRESS_SLOP_PX } from "./longPressModel";
import { cancelPendingPress } from "./pendingPress";
import { useMobileMessagePress } from "./useMobileMessagePress";

type Handlers = ReturnType<typeof useMobileMessagePress>;

function handlers(): Handlers {
  let result: Handlers = {};
  function Probe() {
    result = useMobileMessagePress(true);
    return null;
  }
  renderToStaticMarkup(<Probe />);
  return result;
}

class FakeElement {
  closest(_selector: string): FakeElement | null { return null; }
}

function row() {
  const dispatched: Event[] = [];
  const element = Object.assign(new FakeElement(), {
    isConnected: true,
    attrs: new Set<string>(),
    setAttribute(name: string) { this.attrs.add(name); },
    removeAttribute(name: string) { this.attrs.delete(name); },
    contains: () => true,
    dispatchEvent(event: Event) { dispatched.push(event); return true; },
  });
  return { element, dispatched };
}

function down(h: Handlers, element: unknown, x = 20, y = 20, target: unknown = element) {
  h.onPointerDown?.({ isPrimary: true, pointerType: "touch", button: 0, clientX: x, clientY: y,
    currentTarget: element, target } as never);
}

describe("a long press on a message (phone)", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal("window", { getSelection: () => null, addEventListener: () => undefined, removeEventListener: () => undefined });
    vi.stubGlobal("Element", FakeElement);
    vi.stubGlobal("MouseEvent", class { type: string; constructor(type: string) { this.type = type; } });
  });
  afterEach(() => {
    cancelPendingPress();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("holds for about half a second", () => {
    expect(LONG_PRESS_MS).toBeGreaterThanOrEqual(450);
    expect(LONG_PRESS_MS).toBeLessThanOrEqual(500);
  });

  it("opens the menu (a contextmenu from the row) once the hold time has passed, not before", () => {
    const { element, dispatched } = row();
    const h = handlers();
    down(h, element);
    vi.advanceTimersByTime(LONG_PRESS_MS - 1);
    expect(dispatched).toHaveLength(0);
    vi.advanceTimersByTime(1);
    expect(dispatched.map((event) => (event as unknown as { type: string }).type)).toEqual(["contextmenu"]);
  });

  it("is cancelled by a move past the slop, but not by a small tremor", () => {
    const { element, dispatched } = row();
    const h = handlers();
    down(h, element);
    h.onPointerMove?.({ clientX: 20 + LONG_PRESS_SLOP_PX - 1, clientY: 20 } as never);
    vi.advanceTimersByTime(LONG_PRESS_MS);
    expect(dispatched).toHaveLength(1);

    const second = row();
    down(h, second.element);
    h.onPointerMove?.({ clientX: 20 + LONG_PRESS_SLOP_PX + 5, clientY: 20 } as never);
    vi.advanceTimersByTime(LONG_PRESS_MS);
    expect(second.dispatched).toHaveLength(0);
  });

  it("is cancelled by a release, a cancelled pointer, and a page scroll", () => {
    const h = handlers();
    for (const end of [() => h.onPointerUp?.({} as never), () => h.onPointerCancel?.({} as never)]) {
      const { element, dispatched } = row();
      down(h, element);
      vi.advanceTimersByTime(LONG_PRESS_MS - 100);
      end();
      vi.advanceTimersByTime(LONG_PRESS_MS);
      expect(dispatched).toHaveLength(0);
    }
    const scrolled = row();
    down(h, scrolled.element);
    cancelPendingPress(); // what the page's scroll listener calls
    vi.advanceTimersByTime(LONG_PRESS_MS);
    expect(scrolled.dispatched).toHaveLength(0);
  });

  it("leaves a press on a button or a link to that control", () => {
    const { element, dispatched } = row();
    const h = handlers();
    const button = new FakeElement();
    button.closest = (selector: string) => (selector.includes("button") ? button : null);
    down(h, element, 20, 20, button);
    vi.advanceTimersByTime(LONG_PRESS_MS);
    expect(dispatched).toHaveLength(0);
  });

  it("ignores a mouse press: the desktop has the hover bar and the context menu", () => {
    const { element, dispatched } = row();
    const h = handlers();
    h.onPointerDown?.({ isPrimary: true, pointerType: "mouse", button: 0, clientX: 1, clientY: 1,
      currentTarget: element, target: element } as never);
    vi.advanceTimersByTime(LONG_PRESS_MS);
    expect(dispatched).toHaveLength(0);
  });
});
