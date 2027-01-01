import type { KeyboardEvent, ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { ControlTextArea, focusControlLayer } from "./StreamControl";

function textArea(phone: boolean): string {
  return renderToStaticMarkup(
    <ControlTextArea
      inputRef={{ current: null }}
      phone={phone}
      onChange={() => undefined}
      onCompositionEnd={() => undefined}
      onKeyDown={() => undefined}
      onKeyUp={() => undefined}
    />,
  );
}

describe("the controller's text field", () => {
  it("focuses the touch layer without opening or dismissing the keyboard", () => {
    const input = { focus: vi.fn() } as unknown as HTMLTextAreaElement;
    const ownerDocument = { activeElement: null as Element | null };
    const layer = { focus: vi.fn(), ownerDocument } as unknown as HTMLElement;
    focusControlLayer(layer, input, true);
    expect(layer.focus).toHaveBeenCalledOnce();
    expect(input.focus).not.toHaveBeenCalled();
    ownerDocument.activeElement = input;
    focusControlLayer(layer, input, true);
    expect(layer.focus).toHaveBeenCalledOnce();
  });

  it("never takes focus on its own", () => {
    // autofocus would pull the first keystrokes of the page into a grant the
    // person has only just accepted; focus must follow an explicit click.
    expect(textArea(false).toLowerCase()).not.toContain("autofocus");
    expect(textArea(true).toLowerCase()).not.toContain("autofocus");
    expect(textArea(false)).toContain('aria-hidden="true"');
    expect(textArea(true)).toContain('aria-hidden="false"');
  });

  it("handles each key once, never again in the layer around it", () => {
    const onKeyDown = vi.fn();
    const onKeyUp = vi.fn();
    const field = ControlTextArea({
      inputRef: { current: null },
      phone: false,
      onChange: () => undefined,
      onCompositionEnd: () => undefined,
      onKeyDown,
      onKeyUp,
    }) as ReactElement<{
      onKeyDown: (event: KeyboardEvent<HTMLTextAreaElement>) => void;
      onKeyUp: (event: KeyboardEvent<HTMLTextAreaElement>) => void;
    }>;
    for (const kind of ["onKeyDown", "onKeyUp"] as const) {
      const stopPropagation = vi.fn();
      const event = { key: "Escape", stopPropagation } as unknown as KeyboardEvent<HTMLTextAreaElement>;
      field.props[kind](event);
      // A bubbling Escape would reach the layer's own handler as a second press and release control.
      expect(stopPropagation).toHaveBeenCalledOnce();
    }
    expect(onKeyDown).toHaveBeenCalledOnce();
    expect(onKeyUp).toHaveBeenCalledOnce();
  });
});
