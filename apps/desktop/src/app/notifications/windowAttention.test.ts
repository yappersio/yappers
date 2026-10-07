import { describe, expect, it } from "vitest";

import { createWindowAttention } from "./windowAttention";

/** A window whose page state and focus signals the test drives. */
function fakeWindow(start: { visible: boolean; hasFocus: boolean }) {
  const page = { ...start };
  let visibility = () => undefined as void;
  let focus = (_focused: boolean) => undefined as void;
  const attention = createWindowAttention({
    visible: () => page.visible,
    hasFocus: () => page.hasFocus,
    followVisibility(changed) {
      visibility = changed;
    },
    followFocus(changed) {
      focus = changed;
    },
  });
  return {
    attention,
    page,
    visibilityChanged: () => visibility(),
    focusSignal: (focused: boolean) => focus(focused),
  };
}

describe("window attention", () => {
  it("is attended in a visible, focused window", () => {
    const { attention } = fakeWindow({ visible: true, hasFocus: true });
    expect(attention.attended()).toBe(true);
  });

  it("is not attended in a window in the background", () => {
    const { attention } = fakeWindow({ visible: true, hasFocus: false });
    expect(attention.attended()).toBe(false);
  });

  it("is not attended in a hidden window, even one that still reports focus (the tray)", () => {
    const { attention } = fakeWindow({ visible: false, hasFocus: true });
    expect(attention.attended()).toBe(false);
  });

  it("follows a native blur the page never reports: WebView2's minimised window", () => {
    const window = fakeWindow({ visible: true, hasFocus: true });
    expect(window.attention.attended()).toBe(true);
    window.focusSignal(false);
    // The page still says visible and focused; the window is minimised all the same.
    expect(window.attention.attended()).toBe(false);
    window.focusSignal(true);
    expect(window.attention.attended()).toBe(true);
  });

  it("tells each return to the window once, and not after the removal", () => {
    const window = fakeWindow({ visible: true, hasFocus: true });
    let returns = 0;
    const remove = window.attention.onAttended(() => {
      returns += 1;
    });
    window.focusSignal(false);
    window.focusSignal(true);
    // A second focus signal from the other source is the same return.
    window.focusSignal(true);
    expect(returns).toBe(1);

    window.page.visible = false;
    window.visibilityChanged();
    window.page.visible = true;
    window.visibilityChanged();
    expect(returns).toBe(2);

    remove();
    window.focusSignal(false);
    window.focusSignal(true);
    expect(returns).toBe(2);
  });

  it("does not tell a return while the page still reports itself unfocused", () => {
    const window = fakeWindow({ visible: true, hasFocus: false });
    let returns = 0;
    window.attention.onAttended(() => {
      returns += 1;
    });
    window.focusSignal(true);
    expect(returns).toBe(0);
    window.page.hasFocus = true;
    window.focusSignal(true);
    expect(returns).toBe(1);
  });
});
