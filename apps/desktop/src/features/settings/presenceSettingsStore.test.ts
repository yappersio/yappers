import { beforeEach, describe, expect, it, vi } from "vitest";

import type { PresenceSettings } from "../../bridge/scopedPresenceBridge";

import { createPresenceSettingsStore } from "./presenceSettingsStore";

const BOTH_ON: PresenceSettings = { shareStatus: true, typingIndicators: true };
const HIDDEN: PresenceSettings = { shareStatus: false, typingIndicators: true };
const SILENT: PresenceSettings = { shareStatus: true, typingIndicators: false };
const NEITHER: PresenceSettings = { shareStatus: false, typingIndicators: false };

interface Deferred<T> {
  promise: Promise<T>;
  resolve(value: T): void;
  reject(error: unknown): void;
}

function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

async function settle(): Promise<void> {
  for (let turn = 0; turn < 12; turn += 1) await Promise.resolve();
}

/** A store over a fake backend that holds `held` and applies every write it takes. */
function setup(held: PresenceSettings = BOTH_ON) {
  const backend = { held };
  const read = vi.fn(async () => ({ ...backend.held }));
  const write = vi.fn(async (settings: PresenceSettings) => {
    backend.held = { ...settings };
    return { ...settings };
  });
  const changed = vi.fn();
  const store = createPresenceSettingsStore({ read, write, changed });
  return { store, backend, read, write, changed };
}

describe("reading this device's presence settings", () => {
  it("starts unread, then holds what the backend holds", async () => {
    const { store } = setup(HIDDEN);
    expect(store.getState()).toMatchObject({ phase: "idle", settings: null, pending: null });
    const loading = store.getState().load();
    expect(store.getState().phase).toBe("loading");
    await loading;
    expect(store.getState()).toMatchObject({ phase: "ready", settings: HIDDEN, errorCode: null });
  });

  it("says a first read failed, with the backend's code, and reads again on request", async () => {
    const { store, read } = setup();
    read.mockRejectedValueOnce({ code: "backend_unavailable" });
    await store.getState().load();
    expect(store.getState()).toMatchObject({
      phase: "error",
      errorCode: "backend_unavailable",
      settings: null,
    });
    await store.getState().load();
    expect(store.getState()).toMatchObject({ phase: "ready", settings: BOTH_ON, errorCode: null });
  });

  it("keeps showing the settings when a later read fails", async () => {
    const { store, read } = setup(HIDDEN);
    await store.getState().load();
    read.mockRejectedValueOnce(new Error("locked"));
    await store.getState().load();
    expect(store.getState()).toMatchObject({ phase: "ready", settings: HIDDEN, errorCode: null });
  });

  it("answers only for the newest read", async () => {
    const { store, read } = setup();
    const first = deferred<PresenceSettings>();
    read.mockReturnValueOnce(first.promise);
    const older = store.getState().load();
    read.mockResolvedValueOnce(HIDDEN);
    await store.getState().load();
    first.resolve(BOTH_ON);
    await older;
    expect(store.getState().settings).toEqual(HIDDEN);
  });
});

describe("changing the presence settings", () => {
  let fixture: ReturnType<typeof setup>;

  beforeEach(async () => {
    fixture = setup();
    await fixture.store.getState().load();
  });

  it("saves both values at once and shows the choice until the backend answers", async () => {
    const { store, write } = fixture;
    const saved = deferred<PresenceSettings>();
    write.mockReturnValueOnce(saved.promise);
    store.getState().update({ shareStatus: false });
    expect(write).toHaveBeenCalledWith(HIDDEN);
    expect(store.getState()).toMatchObject({ pending: HIDDEN, settings: BOTH_ON });
    saved.resolve(HIDDEN);
    await settle();
    expect(store.getState()).toMatchObject({ pending: null, settings: HIDDEN, saveFailure: null });
  });

  it("changes nothing, and sends nothing, for a choice that is already the setting", async () => {
    const { store, write } = fixture;
    store.getState().update({ shareStatus: true });
    store.getState().update({});
    await settle();
    expect(write).not.toHaveBeenCalled();
    expect(store.getState().pending).toBeNull();
  });

  it("sends a second change made while the first is out when it lands, carrying both", async () => {
    const { store, write, backend } = fixture;
    const first = deferred<PresenceSettings>();
    write.mockReturnValueOnce(first.promise);
    store.getState().update({ shareStatus: false });
    store.getState().update({ typingIndicators: false });
    expect(store.getState().pending).toEqual(NEITHER);
    // One write at a time: the second waits for the first.
    expect(write).toHaveBeenCalledTimes(1);
    first.resolve(HIDDEN);
    await settle();
    expect(write).toHaveBeenCalledTimes(2);
    expect(write).toHaveBeenLastCalledWith(NEITHER);
    expect(backend.held).toEqual(NEITHER);
    expect(store.getState()).toMatchObject({ pending: null, settings: NEITHER });
  });

  it("sends a change back to what it was as its own write, so the last choice wins", async () => {
    const { store, write, backend } = fixture;
    const first = deferred<PresenceSettings>();
    write.mockReturnValueOnce(first.promise);
    store.getState().update({ shareStatus: false });
    store.getState().update({ shareStatus: true });
    first.resolve(HIDDEN);
    await settle();
    expect(write).toHaveBeenCalledTimes(2);
    expect(backend.held).toEqual(BOTH_ON);
    expect(store.getState()).toMatchObject({ pending: null, settings: BOTH_ON });
  });

  it("ignores a change until the settings were read", async () => {
    const unread = setup();
    unread.store.getState().update({ shareStatus: false });
    await settle();
    expect(unread.write).not.toHaveBeenCalled();
    expect(unread.store.getState().pending).toBeNull();
  });

  it("drops a read still out when a change is made, so it never restores the old value", async () => {
    const { store, read, write } = fixture;
    const late = deferred<PresenceSettings>();
    read.mockReturnValueOnce(late.promise);
    const reading = store.getState().load();
    store.getState().update({ shareStatus: false });
    await settle();
    late.resolve(BOTH_ON);
    await reading;
    expect(write).toHaveBeenCalledTimes(1);
    expect(store.getState().settings).toEqual(HIDDEN);
  });

  it("has the Spaces on screen read presence again after a write, network or not", async () => {
    const { store, changed } = fixture;
    store.getState().update({ shareStatus: false });
    await settle();
    expect(changed).toHaveBeenCalledTimes(1);
    store.getState().update({ shareStatus: true });
    await settle();
    expect(changed).toHaveBeenCalledTimes(2);
  });
});

describe("a save that fails", () => {
  let fixture: ReturnType<typeof setup>;

  beforeEach(async () => {
    fixture = setup();
    await fixture.store.getState().load();
  });

  it("reads the settings back and says nothing changed when nothing did", async () => {
    const { store, write, changed } = fixture;
    write.mockRejectedValueOnce({ code: "presence_settings_unavailable" });
    store.getState().update({ typingIndicators: false });
    await settle();
    expect(store.getState()).toMatchObject({
      pending: null,
      settings: BOTH_ON,
      saveFailure: "unchanged",
    });
    // The Spaces read their presence again even so.
    expect(changed).toHaveBeenCalledTimes(1);
  });

  it("says it lasts until restart when the backend still turned it off for this run", async () => {
    const { store, write, backend } = fixture;
    write.mockImplementationOnce(async () => {
      backend.held = { ...SILENT };
      throw { code: "presence_settings_unavailable" };
    });
    store.getState().update({ typingIndicators: false });
    await settle();
    expect(store.getState()).toMatchObject({
      pending: null,
      settings: SILENT,
      saveFailure: "applied",
    });
  });

  it("says it does not know when the settings cannot be read back either", async () => {
    const { store, write, read } = fixture;
    write.mockRejectedValueOnce(new Error("gone"));
    read.mockRejectedValueOnce(new Error("gone"));
    store.getState().update({ shareStatus: false });
    await settle();
    expect(store.getState()).toMatchObject({
      pending: null,
      settings: BOTH_ON,
      saveFailure: "unknown",
    });
  });

  it("keeps unknown after a failed retry and clears it only after a current successful read", async () => {
    const { store, write, read } = fixture;
    write.mockRejectedValueOnce(new Error("write unavailable"));
    read.mockRejectedValueOnce(new Error("readback unavailable"));
    store.getState().update({ shareStatus: false });
    await settle();
    expect(store.getState().saveFailure).toBe("unknown");
    read.mockRejectedValueOnce(new Error("retry unavailable"));
    await store.getState().load();
    expect(store.getState().saveFailure).toBe("unknown");
    read.mockResolvedValueOnce(HIDDEN);
    await store.getState().load();
    expect(store.getState().settings).toEqual(HIDDEN);
    expect(store.getState().saveFailure).toBeNull();
  });

  it("drops the change that waited behind it, and clears the notice at the next", async () => {
    const { store, write } = fixture;
    const first = deferred<PresenceSettings>();
    write.mockReturnValueOnce(first.promise);
    store.getState().update({ shareStatus: false });
    store.getState().update({ typingIndicators: false });
    first.reject({ code: "presence_settings_unavailable" });
    await settle();
    expect(write).toHaveBeenCalledTimes(1);
    expect(store.getState()).toMatchObject({ pending: null, saveFailure: "unchanged", saveErrorCode: "presence_settings_unavailable" });
    store.getState().update({ shareStatus: false });
    expect(store.getState().saveFailure).toBeNull();
    expect(store.getState().saveErrorCode).toBeNull();
    await settle();
    expect(store.getState()).toMatchObject({ settings: HIDDEN, pending: null, saveFailure: null });
  });
});
