import { describe, expect, it, vi } from "vitest";

import type { StreamVolume } from "../../bridge/screenShareBridge";

import { createStreamVolumeStore, shownVolume } from "./streamVolumeStore";

const AS_SENT: StreamVolume = { gainPercent: 100, muted: false };

/** A backend whose writes the test answers one at a time. */
function setup(options: { read?: () => Promise<StreamVolume> } = {}) {
  const answers: Array<{ resolve(volume: StreamVolume): void; reject(error: unknown): void }> = [];
  const read = vi.fn(options.read ?? (() => Promise.resolve(AS_SENT)));
  const write = vi.fn(
    (_volume: StreamVolume) =>
      new Promise<StreamVolume>((resolve, reject) => answers.push({ resolve, reject })),
  );
  const volume = createStreamVolumeStore({ read, write });
  return { volume, read, write, answers, state: () => volume.store.getState() };
}

async function settle() {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

describe("the stream volume", () => {
  it("is unknown until the backend answers, shows as sent meanwhile, and then the backend's", async () => {
    const { volume, state } = setup({
      read: () => Promise.resolve({ gainPercent: 60, muted: true }),
    });
    expect(state().value).toBeNull();
    expect(shownVolume(state())).toEqual(AS_SENT);
    await volume.load();
    expect(shownVolume(state())).toEqual({ gainPercent: 60, muted: true });
  });

  it("changes nothing while the volume is unknown", async () => {
    const { volume, write } = setup({ read: () => Promise.reject(new Error("unreadable")) });
    await volume.load();
    await volume.set({ gainPercent: 20, muted: false });
    expect(write).not.toHaveBeenCalled();
  });

  it("shows a change at once and keeps what the backend says it now holds", async () => {
    const { volume, write, answers, state } = setup();
    await volume.load();
    const changing = volume.set({ gainPercent: 150, muted: false });
    expect(shownVolume(state())).toEqual({ gainPercent: 150, muted: false });
    expect(write).toHaveBeenCalledWith({ gainPercent: 150, muted: false });
    answers[0]?.resolve({ gainPercent: 150, muted: false });
    await changing;
    expect(state()).toEqual({
      value: { gainPercent: 150, muted: false },
      pending: null,
      failed: false,
    });
  });

  it("sends only the newest of the changes made while one round-trips", async () => {
    const { volume, write, answers, state } = setup();
    await volume.load();
    const first = volume.set({ gainPercent: 110, muted: false });
    void volume.set({ gainPercent: 120, muted: false });
    void volume.set({ gainPercent: 130, muted: false });
    expect(shownVolume(state()).gainPercent).toBe(130);
    expect(write).toHaveBeenCalledTimes(1);
    answers[0]?.resolve({ gainPercent: 110, muted: false });
    await settle();
    expect(write).toHaveBeenCalledTimes(2);
    expect(write).toHaveBeenLastCalledWith({ gainPercent: 130, muted: false });
    // What shows stays the newest change while it goes out.
    expect(shownVolume(state()).gainPercent).toBe(130);
    answers[1]?.resolve({ gainPercent: 130, muted: false });
    await first;
    expect(state()).toEqual({
      value: { gainPercent: 130, muted: false },
      pending: null,
      failed: false,
    });
  });

  it("goes back to the backend's volume after a refusal and says so; the next starts clean", async () => {
    const { volume, answers, state } = setup();
    await volume.load();
    const refused = volume.set({ gainPercent: 30, muted: false });
    answers[0]?.reject({ code: "screen_share_settings_unavailable" });
    await refused;
    expect(state()).toEqual({ value: AS_SENT, pending: null, failed: true });
    const again = volume.set({ gainPercent: 30, muted: true });
    expect(state().failed).toBe(false);
    answers[1]?.resolve({ gainPercent: 30, muted: true });
    await again;
    expect(state().value).toEqual({ gainPercent: 30, muted: true });
  });

  it("keeps a change made while the volume was read over the older answer", async () => {
    const reads: Array<(volume: StreamVolume) => void> = [];
    const { volume, answers, state } = setup({
      read: () => new Promise<StreamVolume>((resolve) => reads.push(resolve)),
    });
    const first = volume.load();
    reads[0]?.(AS_SENT);
    await first;
    // The stage opens again and reads while a change goes out and is answered.
    const reading = volume.load();
    const changing = volume.set({ gainPercent: 10, muted: false });
    answers[0]?.resolve({ gainPercent: 10, muted: false });
    await changing;
    reads[1]?.(AS_SENT);
    await reading;
    expect(state().value).toEqual({ gainPercent: 10, muted: false });
  });
});
