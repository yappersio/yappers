import { describe, expect, it, vi } from "vitest";

import { guardDecision, installBrowserGuard, registerWindowMenu, type GuardKey } from "./browserGuard";

/** "Ctrl+Shift+R" to a key event; a combo ending in "++" presses the plus key. */
function keyOf(combo: string, code = ""): GuardKey {
  const plus = combo.endsWith("++");
  const parts = (plus ? combo.slice(0, -1) : combo).split("+");
  const key = plus ? "+" : parts.at(-1)!;
  return {
    key,
    code,
    ctrlKey: parts.includes("Ctrl"),
    shiftKey: parts.includes("Shift"),
    altKey: parts.includes("Alt"),
    metaKey: false,
  };
}

const dev = { production: false, windowMenu: false };
const prod = { production: true, windowMenu: false };

/** Every browser accelerator of design-system 6.2 that is always prevented. */
const ALWAYS = [
  "Ctrl+f",
  "Ctrl+p",
  "Ctrl+Shift+P",
  "Ctrl+s",
  "Ctrl+o",
  "Ctrl+u",
  "Ctrl+j",
  "Ctrl+h",
  "Ctrl+g",
  "Ctrl+Shift+G",
  "F3",
  "Shift+F3",
  "F7",
  "Ctrl+=",
  "Ctrl+Shift++",
  "Ctrl+-",
  "Ctrl+0",
  "BrowserBack",
  "BrowserForward",
  "Alt+ArrowLeft",
  "Alt+ArrowRight",
];

/** Reload and DevTools: prevented in production builds only. */
const PRODUCTION_ONLY = ["F5", "Ctrl+F5", "Ctrl+r", "Ctrl+Shift+R", "F12", "Ctrl+Shift+I", "Ctrl+Shift+J", "Ctrl+Shift+C"];

/** Editing and Yappers's own shortcuts: never touched. */
const UNTOUCHED = [
  "Ctrl+a",
  "Ctrl+c",
  "Ctrl+v",
  "Ctrl+x",
  "Ctrl+z",
  "Ctrl+y",
  "Backspace",
  "Ctrl+Backspace",
  "Delete",
  "ArrowLeft",
  "Shift+ArrowRight",
  "Ctrl+ArrowLeft",
  "Home",
  "End",
  "PageUp",
  "Ctrl+k",
  "Alt+ArrowUp",
  "Ctrl+Alt+ArrowDown",
  "F6",
  "F8",
  "Escape",
  "Ctrl+Alt+f",
];

describe("browser-surface guard decisions", () => {
  it.each(ALWAYS)("prevents %s in every build", (combo) => {
    expect(guardDecision(keyOf(combo), dev)).toBe("prevent");
    expect(guardDecision(keyOf(combo), prod)).toBe("prevent");
  });

  it("prevents the numpad zoom keys by code", () => {
    expect(guardDecision({ ...keyOf("Ctrl+x"), key: "+", code: "NumpadAdd" }, dev)).toBe("prevent");
    expect(guardDecision({ ...keyOf("Ctrl+x"), key: "-", code: "NumpadSubtract" }, dev)).toBe("prevent");
    expect(guardDecision({ ...keyOf("Ctrl+x"), key: "0", code: "Numpad0" }, dev)).toBe("prevent");
  });

  it.each(PRODUCTION_ONLY)("prevents %s in production only", (combo) => {
    expect(guardDecision(keyOf(combo), prod)).toBe("prevent");
    expect(guardDecision(keyOf(combo), dev)).toBe("pass");
  });

  it.each(UNTOUCHED)("leaves %s alone", (combo) => {
    expect(guardDecision(keyOf(combo), prod)).toBe("pass");
  });

  it("matches letters by physical key on non-Latin layouts", () => {
    expect(guardDecision({ ...keyOf("Ctrl+x"), key: "\u0430", code: "KeyF" }, dev)).toBe("prevent");
    expect(guardDecision({ ...keyOf("Ctrl+x"), key: "\u03c0", code: "KeyP" }, dev)).toBe("prevent");
    expect(guardDecision({ ...keyOf("Ctrl+x"), key: "\u0441", code: "KeyC" }, dev)).toBe("pass");
  });

  it("leaves numpad Ctrl+Insert (copy, NumLock off) alone", () => {
    expect(guardDecision({ ...keyOf("Ctrl+x"), key: "Insert", code: "Numpad0" }, dev)).toBe("pass");
    expect(guardDecision({ ...keyOf("Ctrl+x"), key: "0", code: "Numpad0" }, dev)).toBe("prevent");
  });

  it("leaves IME composition alone", () => {
    expect(guardDecision({ ...keyOf("Ctrl+f"), isComposing: true }, prod)).toBe("pass");
    expect(guardDecision({ ...keyOf("Ctrl+f"), keyCode: 229 }, prod)).toBe("pass");
  });

  it("routes Alt+Space to the window menu only while one is registered", () => {
    const altSpace = { ...keyOf("Alt+ "), code: "Space" };
    expect(guardDecision(altSpace, { production: false, windowMenu: true })).toBe("window-menu");
    expect(guardDecision(altSpace, dev)).toBe("pass");
  });
});

describe("installed guard", () => {
  function fakeWindow() {
    const listeners = new Map<string, { listener: (event: never) => void; options: unknown }>();
    const win = {
      addEventListener: (type: string, listener: (event: never) => void, options: unknown) =>
        listeners.set(type, { listener, options }),
      removeEventListener: (type: string) => listeners.delete(type),
    };
    return { win: win as unknown as Window, listeners };
  }

  function keyEvent(combo: string, repeat = false) {
    return { ...keyOf(combo), repeat, preventDefault: vi.fn(), stopPropagation: vi.fn() };
  }

  it("prevents defaults in the capture phase and never stops propagation", () => {
    const { win, listeners } = fakeWindow();
    const remove = installBrowserGuard(win, { production: true });
    const keydown = listeners.get("keydown")!;
    expect(keydown.options).toEqual({ capture: true });
    for (const combo of [...ALWAYS, ...PRODUCTION_ONLY, ...UNTOUCHED]) {
      const event = keyEvent(combo);
      keydown.listener(event as never);
      expect(event.preventDefault).toHaveBeenCalledTimes(UNTOUCHED.includes(combo) ? 0 : 1);
      expect(event.stopPropagation).not.toHaveBeenCalled();
    }
    remove();
    expect(listeners.size).toBe(0);
  });

  it("prevents every Ctrl+wheel with a non-passive listener", () => {
    const { win, listeners } = fakeWindow();
    installBrowserGuard(win, { production: false });
    const wheel = listeners.get("wheel")!;
    expect(wheel.options).toEqual({ capture: true, passive: false });
    const pinch = { ctrlKey: true, preventDefault: vi.fn() };
    const scroll = { ctrlKey: false, preventDefault: vi.fn() };
    wheel.listener(pinch as never);
    wheel.listener(scroll as never);
    expect(pinch.preventDefault).toHaveBeenCalled();
    expect(scroll.preventDefault).not.toHaveBeenCalled();
  });

  it("opens the registered window menu once per press of Alt+Space", () => {
    const { win, listeners } = fakeWindow();
    installBrowserGuard(win, { production: false });
    const open = vi.fn();
    const unregister = registerWindowMenu(open);
    const keydown = listeners.get("keydown")!;
    const press = { ...keyEvent("Alt+ "), code: "Space" };
    keydown.listener(press as never);
    keydown.listener({ ...press, repeat: true } as never);
    expect(open).toHaveBeenCalledTimes(1);
    expect(press.preventDefault).toHaveBeenCalled();
    unregister();
    const after = { ...keyEvent("Alt+ "), code: "Space" };
    keydown.listener(after as never);
    expect(after.preventDefault).not.toHaveBeenCalled();
  });
});
