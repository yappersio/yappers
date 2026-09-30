import type { MouseEvent } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { uiSound } from "../../../app/sounds/uiSounds";
import { pressButton } from "./HubButton";

vi.mock("../../../app/sounds/uiSounds", () => ({ uiSound: vi.fn() }));

function press() {
  const order: string[] = [];
  vi.mocked(uiSound).mockImplementation(() => void order.push("sound"));
  const event = { preventDefault: vi.fn() } as unknown as MouseEvent<HTMLButtonElement>;
  const onClick = vi.fn(() => void order.push("click"));
  return { event, onClick, order };
}

beforeEach(() => {
  vi.mocked(uiSound).mockReset();
});

describe("a press on a button", () => {
  it("asks for the click sound, then hands the click on", () => {
    const { event, onClick, order } = press();
    pressButton(false, event, onClick);
    expect(vi.mocked(uiSound).mock.calls).toEqual([["click"]]);
    expect(onClick).toHaveBeenCalledWith(event);
    expect(order).toEqual(["sound", "click"]);
    expect(event.preventDefault).not.toHaveBeenCalled();
  });

  it("makes no sound and hands nothing on while the button is blocked", () => {
    const { event, onClick } = press();
    pressButton(true, event, onClick);
    expect(uiSound).not.toHaveBeenCalled();
    expect(onClick).not.toHaveBeenCalled();
    expect(event.preventDefault).toHaveBeenCalledTimes(1);
  });

  it("is heard for a button that has no click handler", () => {
    const { event } = press();
    expect(() => pressButton(false, event, undefined)).not.toThrow();
    expect(vi.mocked(uiSound).mock.calls).toEqual([["click"]]);
  });
});
