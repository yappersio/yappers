import { describe, expect, it } from "vitest";

import type { ScopedVoiceMicTest } from "../../bridge/scopedVoiceBridge";

import {
  createScopedVoiceMicTestStore,
  MIC_TEST_OFF,
  NO_MIC_LEVEL,
} from "./scopedVoiceMicTestStore";

const listening: ScopedVoiceMicTest = {
  active: true,
  hearing: false,
  source: "device",
  error: null,
};

describe("the microphone test store", () => {
  it("starts with the test off, no level and nothing pending", () => {
    const state = createScopedVoiceMicTestStore().getState();
    expect(state.status).toEqual(MIC_TEST_OFF);
    expect(state.level).toEqual(NO_MIC_LEVEL);
    expect(state.pending).toBe(false);
    expect(state.errorCode).toBeNull();
  });

  it("lands a status only when no newer one already has", () => {
    const store = createScopedVoiceMicTestStore();
    store.getState().applyStatus(5, { ...listening, hearing: true });
    store.getState().applyStatus(4, listening);
    expect(store.getState().status.hearing).toBe(true);
    store.getState().applyStatus(6, listening);
    expect(store.getState().status.hearing).toBe(false);
    expect(store.getState().appliedGeneration).toBe(6);
  });

  it("takes a level only while the test runs, and drops it when the test stops", () => {
    const store = createScopedVoiceMicTestStore();
    store.getState().setLevel({ level: 0.5, open: true });
    expect(store.getState().level).toEqual(NO_MIC_LEVEL);

    store.getState().applyStatus(1, listening);
    store.getState().setLevel({ level: 0.5, open: true });
    expect(store.getState().level).toEqual({ level: 0.5, open: true });

    store.getState().applyStatus(2, MIC_TEST_OFF);
    expect(store.getState().level).toEqual(NO_MIC_LEVEL);
  });

  it("keeps the level across a status that keeps the test running", () => {
    const store = createScopedVoiceMicTestStore();
    store.getState().applyStatus(1, listening);
    store.getState().setLevel({ level: 0.3, open: false });
    store.getState().applyStatus(2, { ...listening, hearing: true });
    expect(store.getState().level).toEqual({ level: 0.3, open: false });
  });

  it("marks a command begun and finished, with its refusal until the next begins", () => {
    const store = createScopedVoiceMicTestStore();
    store.getState().begin();
    expect(store.getState().pending).toBe(true);
    store.getState().finish("scoped_storage_unavailable");
    expect(store.getState().pending).toBe(false);
    expect(store.getState().errorCode).toBe("scoped_storage_unavailable");
    store.getState().begin();
    expect(store.getState().errorCode).toBeNull();
  });

  it("resets to the test off but keeps counting generations, so a stale status stays stale", () => {
    const store = createScopedVoiceMicTestStore();
    store.getState().applyStatus(9, listening);
    store.getState().setLevel({ level: 0.8, open: true });
    store.getState().begin();
    store.getState().reset();
    expect(store.getState().status).toEqual(MIC_TEST_OFF);
    expect(store.getState().level).toEqual(NO_MIC_LEVEL);
    expect(store.getState().pending).toBe(false);
    store.getState().applyStatus(8, listening);
    expect(store.getState().status).toEqual(MIC_TEST_OFF);
  });
});
