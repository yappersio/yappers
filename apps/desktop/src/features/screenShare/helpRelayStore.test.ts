import { describe, expect, it, vi } from "vitest";

import { createHelpRelayStore } from "./helpRelayStore";

function setup(
  options: {
    read?: () => Promise<boolean>;
    write?: (enabled: boolean) => Promise<boolean>;
  } = {},
) {
  const read = vi.fn(options.read ?? (() => Promise.resolve(true)));
  const write = vi.fn(options.write ?? ((enabled: boolean) => Promise.resolve(enabled)));
  const help = createHelpRelayStore({ read, write });
  return { help, read, write, state: () => help.store.getState() };
}

describe("Help relay calls and streams", () => {
  it("is unknown until the backend answers, and then shows its setting", async () => {
    const { help, state } = setup({ read: () => Promise.resolve(false) });
    expect(state().value).toBeNull();
    await help.load();
    expect(state().value).toBe(false);
  });

  it("stays unknown when the setting cannot be read", async () => {
    const { help, state } = setup({
      read: () => Promise.reject({ code: "screen_share_settings_unavailable" }),
    });
    await help.load();
    expect(state()).toEqual({ value: null, requested: null, failed: false });
  });

  it("holds the switch and changes nothing while the setting is unknown", async () => {
    const { help, write } = setup();
    await help.set(false);
    expect(write).not.toHaveBeenCalled();
  });

  it("shows a change at once and keeps what the backend says it now holds", async () => {
    let answer: (value: boolean) => void = () => {};
    const { help, write, state } = setup({
      write: () => new Promise<boolean>((resolve) => (answer = resolve)),
    });
    await help.load();
    const changing = help.set(false);
    expect(state().requested).toBe(false);
    expect(write).toHaveBeenCalledWith(false);
    answer(false);
    await changing;
    expect(state()).toEqual({ value: false, requested: null, failed: false, errorCode: null });
  });

  it("shows the backend's answer when it holds something else than was asked", async () => {
    const { help, state } = setup({ write: () => Promise.resolve(true) });
    await help.load();
    await help.set(false);
    expect(state().value).toBe(true);
  });

  it("ignores a second change while one is under way", async () => {
    let answer: (value: boolean) => void = () => {};
    const { help, write } = setup({
      write: () => new Promise<boolean>((resolve) => (answer = resolve)),
    });
    await help.load();
    const first = help.set(false);
    await help.set(true);
    expect(write).toHaveBeenCalledTimes(1);
    answer(false);
    await first;
  });

  it("snaps back when the change is refused, says so, and the next change starts clean", async () => {
    const { help, state, write } = setup({
      write: vi
        .fn<(enabled: boolean) => Promise<boolean>>()
        .mockRejectedValueOnce({ code: "screen_share_settings_unavailable" })
        .mockResolvedValueOnce(false),
    });
    await help.load();
    await help.set(false);
    expect(state()).toEqual({ value: true, requested: null, failed: true, errorCode: "screen_share_settings_unavailable" });
    await help.set(false);
    expect(state()).toEqual({ value: false, requested: null, failed: false, errorCode: null });
    expect(write).toHaveBeenCalledTimes(2);
  });

  it("does not let a late read undo a change that started meanwhile", async () => {
    let readAnswer: (value: boolean) => void = () => {};
    let writeAnswer: (value: boolean) => void = () => {};
    const help = createHelpRelayStore({
      read: () => new Promise<boolean>((resolve) => (readAnswer = resolve)),
      write: () => new Promise<boolean>((resolve) => (writeAnswer = resolve)),
    });
    const first = help.load();
    readAnswer(true);
    await first;
    const second = help.load();
    const change = help.set(false);
    readAnswer(true);
    await second;
    expect(help.store.getState().value).toBe(true);
    writeAnswer(false);
    await change;
    expect(help.store.getState().value).toBe(false);
  });
});
