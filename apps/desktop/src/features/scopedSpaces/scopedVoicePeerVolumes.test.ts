import { describe, expect, it, vi } from "vitest";

import type { ScopedVoicePeerVolume } from "../../bridge/scopedVoiceBridge";

import {
  createPeerVolumeSender,
  createScopedVoicePeerVolumesStore,
  DEFAULT_PEER_VOLUME,
  isDefaultPeerVolume,
  loadScopedVoicePeerVolumes,
  type ScopedVoicePeerVolumesStore,
} from "./scopedVoicePeerVolumes";

const MERT = "5".repeat(64);
const LENA = "6".repeat(64);

function deferred<Value>() {
  let resolve!: (value: Value) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<Value>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

async function flush() {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

function volumeOf(
  accountId: string,
  gainPercent: number,
  muted = false,
): ScopedVoicePeerVolume {
  return { accountId, gainPercent, muted };
}

function activeStore(accountId = "acc-1"): ScopedVoicePeerVolumesStore {
  const store = createScopedVoicePeerVolumesStore();
  store.getState().activateAccount(accountId);
  return store;
}

describe("the people's volumes store", () => {
  it("knows the default volume and tells it from any other", () => {
    expect(DEFAULT_PEER_VOLUME).toEqual({ gainPercent: 100, muted: false });
    expect(isDefaultPeerVolume({ gainPercent: 100, muted: false })).toBe(true);
    expect(isDefaultPeerVolume({ gainPercent: 100, muted: true })).toBe(false);
    expect(isDefaultPeerVolume({ gainPercent: 99, muted: false })).toBe(false);
  });

  it("keeps only the volumes that differ from the default", () => {
    const store = activeStore();
    store.getState().setVolume(MERT, { gainPercent: 150, muted: false });
    expect(store.getState().volumes).toEqual({ [MERT]: { gainPercent: 150, muted: false } });
    store.getState().setVolume(MERT, { gainPercent: 100, muted: false });
    expect(store.getState().volumes).toEqual({});
  });

  it("forgets everything of the account it leaves", () => {
    const store = activeStore();
    store.getState().replaceAll([volumeOf(MERT, 150, true)]);
    store.getState().fail(MERT, "scoped_rejected");
    expect(store.getState().status).toBe("ready");
    store.getState().activateAccount("acc-2");
    expect(store.getState()).toMatchObject({
      accountId: "acc-2",
      status: "idle",
      volumes: {},
      failures: {},
    });
  });

  it("notes why a change did not hold, and lets it go", () => {
    const store = activeStore();
    store.getState().fail(MERT, "scoped_rejected");
    store.getState().fail(LENA, "scoped_storage_unavailable");
    store.getState().clearFailure(MERT);
    expect(store.getState().failures).toEqual({ [LENA]: "scoped_storage_unavailable" });
  });
});

describe("loadScopedVoicePeerVolumes", () => {
  it("reads every volume for the active account", async () => {
    const store = activeStore();
    const read = vi.fn().mockResolvedValue([volumeOf(MERT, 150), volumeOf(LENA, 100, true)]);
    const loading = loadScopedVoicePeerVolumes(store, read);
    expect(store.getState().status).toBe("loading");
    await loading;
    expect(store.getState().status).toBe("ready");
    expect(store.getState().volumes).toEqual({
      [MERT]: { gainPercent: 150, muted: false },
      [LENA]: { gainPercent: 100, muted: true },
    });
  });

  it("says so when the volumes could not be read", async () => {
    const store = activeStore();
    await loadScopedVoicePeerVolumes(store, () => Promise.reject(new Error("gone")));
    expect(store.getState().status).toBe("error");
    expect(store.getState().volumes).toEqual({});
  });

  it("lands nothing for an account that is no longer the active one", async () => {
    const store = activeStore("acc-1");
    const answer = deferred<ScopedVoicePeerVolume[]>();
    const loading = loadScopedVoicePeerVolumes(store, () => answer.promise);
    store.getState().activateAccount("acc-2");
    answer.resolve([volumeOf(MERT, 150)]);
    await loading;
    expect(store.getState().accountId).toBe("acc-2");
    expect(store.getState().volumes).toEqual({});
    expect(store.getState().status).toBe("idle");
  });

  it("lands nothing for an earlier activation of the same account (A, B, A; R2-07)", async () => {
    const store = activeStore("acc-1");
    const answer = deferred<ScopedVoicePeerVolume[]>();
    const loading = loadScopedVoicePeerVolumes(store, () => answer.promise);
    store.getState().activateAccount("acc-2");
    store.getState().activateAccount("acc-1");
    answer.reject(new Error("gone"));
    await loading;
    expect(store.getState().status).toBe("idle");
  });

  it("marks no error for an account that is gone when the read fails", async () => {
    const store = activeStore("acc-1");
    const answer = deferred<ScopedVoicePeerVolume[]>();
    const loading = loadScopedVoicePeerVolumes(store, () => answer.promise);
    store.getState().activateAccount("acc-2");
    answer.reject(new Error("gone"));
    await loading;
    expect(store.getState().status).toBe("idle");
  });
});

describe("the volume sender", () => {
  /** A sender whose requests wait for the test to answer them, in the order they were sent. */
  function sender(store: ScopedVoicePeerVolumesStore) {
    const answers: Array<ReturnType<typeof deferred<ScopedVoicePeerVolume>>> = [];
    const send = vi.fn(
      (_accountId: string, _gainPercent: number, _muted: boolean, _commit: boolean) => {
        const answer = deferred<ScopedVoicePeerVolume>();
        answers.push(answer);
        return answer.promise;
      },
    );
    return { volumes: createPeerVolumeSender(store, send), send, answers };
  }

  it("shows a change at once and sends it to the backend", async () => {
    const store = activeStore();
    const { volumes, send, answers } = sender(store);
    volumes.set(MERT, { gainPercent: 150, muted: false }, false);
    expect(store.getState().volumes[MERT]).toEqual({ gainPercent: 150, muted: false });
    expect(send).toHaveBeenCalledWith(MERT, 150, false, false);
    answers[0]?.resolve(volumeOf(MERT, 150));
    await flush();
    expect(store.getState().failures).toEqual({});
  });

  it("rounds and clamps what it sends to 0..=200", () => {
    const store = activeStore();
    const { volumes, send } = sender(store);
    volumes.set(MERT, { gainPercent: 250.4, muted: false }, true);
    volumes.set(LENA, { gainPercent: -5, muted: false }, true);
    expect(send).toHaveBeenNthCalledWith(1, MERT, 200, false, true);
    expect(send).toHaveBeenNthCalledWith(2, LENA, 0, false, true);
    expect(store.getState().volumes[MERT]?.gainPercent).toBe(200);
    expect(store.getState().volumes[LENA]?.gainPercent).toBe(0);
  });

  it("sends one request at a time for a person and keeps only the newest of those that wait", async () => {
    const store = activeStore();
    const { volumes, send, answers } = sender(store);
    volumes.set(MERT, { gainPercent: 110, muted: false }, false);
    volumes.set(MERT, { gainPercent: 120, muted: false }, false);
    volumes.set(MERT, { gainPercent: 130, muted: false }, false);
    expect(send).toHaveBeenCalledTimes(1);
    expect(store.getState().volumes[MERT]?.gainPercent).toBe(130);

    answers[0]?.resolve(volumeOf(MERT, 110));
    await flush();
    expect(send).toHaveBeenCalledTimes(2);
    expect(send).toHaveBeenLastCalledWith(MERT, 130, false, false);
    answers[1]?.resolve(volumeOf(MERT, 130));
    await flush();
    expect(send).toHaveBeenCalledTimes(2);
  });

  it("always sends a release, and never replaces it with a value of the drag", async () => {
    const store = activeStore();
    const { volumes, send, answers } = sender(store);
    volumes.set(MERT, { gainPercent: 110, muted: false }, false);
    volumes.set(MERT, { gainPercent: 140, muted: false }, true);
    volumes.set(MERT, { gainPercent: 150, muted: false }, false);
    answers[0]?.resolve(volumeOf(MERT, 110));
    await flush();
    expect(send).toHaveBeenLastCalledWith(MERT, 150, false, true);
  });

  it("does not make one person's request wait for another's", () => {
    const store = activeStore();
    const { volumes, send } = sender(store);
    volumes.set(MERT, { gainPercent: 120, muted: false }, false);
    volumes.set(LENA, { gainPercent: 80, muted: false }, false);
    expect(send).toHaveBeenCalledTimes(2);
  });

  it("carries a mute like a volume", () => {
    const store = activeStore();
    const { volumes, send } = sender(store);
    volumes.set(MERT, { gainPercent: 100, muted: true }, true);
    expect(send).toHaveBeenCalledWith(MERT, 100, true, true);
    expect(store.getState().volumes[MERT]).toEqual({ gainPercent: 100, muted: true });
  });

  it("puts the last volume the backend accepted back when it refuses", async () => {
    const store = activeStore();
    store.getState().replaceAll([volumeOf(MERT, 150)]);
    const { volumes, answers } = sender(store);
    volumes.set(MERT, { gainPercent: 180, muted: false }, true);
    expect(store.getState().volumes[MERT]?.gainPercent).toBe(180);
    answers[0]?.reject({ code: "scoped_rejected" });
    await flush();
    expect(store.getState().volumes[MERT]).toEqual({ gainPercent: 150, muted: false });
    expect(store.getState().failures[MERT]).toBe("scoped_rejected");
  });

  it("puts the default back when a person with none is refused", async () => {
    const store = activeStore();
    const { volumes, answers } = sender(store);
    volumes.set(MERT, { gainPercent: 30, muted: true }, true);
    answers[0]?.reject({ code: "scoped_invalid_input" });
    await flush();
    expect(store.getState().volumes).toEqual({});
    expect(store.getState().failures[MERT]).toBe("scoped_invalid_input");
  });

  it("leaves a newer change alone when an older one is refused", async () => {
    const store = activeStore();
    const { volumes, send, answers } = sender(store);
    volumes.set(MERT, { gainPercent: 180, muted: false }, false);
    volumes.set(MERT, { gainPercent: 190, muted: false }, false);
    answers[0]?.reject({ code: "scoped_rejected" });
    await flush();
    expect(store.getState().volumes[MERT]?.gainPercent).toBe(190);
    expect(send).toHaveBeenLastCalledWith(MERT, 190, false, false);
  });

  it("keeps a volume that plays but could not be saved, and says so", async () => {
    const store = activeStore();
    const { volumes, answers } = sender(store);
    volumes.set(MERT, { gainPercent: 170, muted: false }, true);
    answers[0]?.reject({ code: "scoped_storage_unavailable" });
    await flush();
    expect(store.getState().volumes[MERT]).toEqual({ gainPercent: 170, muted: false });
    expect(store.getState().failures[MERT]).toBe("scoped_storage_unavailable");
  });

  it("returns to the volume that plays, not the one before it, after a storage failure", async () => {
    const store = activeStore();
    const { volumes, answers } = sender(store);
    volumes.set(MERT, { gainPercent: 170, muted: false }, true);
    answers[0]?.reject({ code: "scoped_storage_unavailable" });
    await flush();
    // The next change is refused: the volume that was playing is the one to go back to.
    volumes.set(MERT, { gainPercent: 60, muted: false }, false);
    answers[1]?.reject({ code: "scoped_rejected" });
    await flush();
    expect(store.getState().volumes[MERT]?.gainPercent).toBe(170);
  });

  it("forgets a reason when the person asks again, and when a kept change succeeds", async () => {
    const store = activeStore();
    const { volumes, answers } = sender(store);
    volumes.set(MERT, { gainPercent: 170, muted: false }, true);
    answers[0]?.reject({ code: "scoped_storage_unavailable" });
    await flush();
    expect(store.getState().failures[MERT]).toBe("scoped_storage_unavailable");

    volumes.set(MERT, { gainPercent: 160, muted: false }, false);
    expect(store.getState().failures).toEqual({});
    answers[1]?.resolve(volumeOf(MERT, 160));
    await flush();

    volumes.set(MERT, { gainPercent: 150, muted: false }, true);
    answers[2]?.reject({ code: "scoped_storage_unavailable" });
    await flush();
    // Reason kept while a live change goes through; a kept one takes it away.
    expect(store.getState().failures[MERT]).toBe("scoped_storage_unavailable");
    volumes.set(MERT, { gainPercent: 140, muted: false }, true);
    answers[3]?.resolve(volumeOf(MERT, 140));
    await flush();
    expect(store.getState().failures).toEqual({});
  });

  it("clears a reason a newer kept change makes moot, even one it waited behind", async () => {
    const store = activeStore();
    const { volumes, answers } = sender(store);
    volumes.set(MERT, { gainPercent: 170, muted: false }, true);
    volumes.set(MERT, { gainPercent: 160, muted: false }, true);
    answers[0]?.reject({ code: "scoped_storage_unavailable" });
    await flush();
    expect(store.getState().failures[MERT]).toBe("scoped_storage_unavailable");
    answers[1]?.resolve(volumeOf(MERT, 160));
    await flush();
    expect(store.getState().failures).toEqual({});
  });

  it("lands nothing for an account that is no longer the active one", async () => {
    const store = activeStore("acc-1");
    const { volumes, send, answers } = sender(store);
    volumes.set(MERT, { gainPercent: 170, muted: false }, true);
    store.getState().activateAccount("acc-2");
    answers[0]?.reject({ code: "scoped_rejected" });
    await flush();
    expect(store.getState().volumes).toEqual({});
    expect(store.getState().failures).toEqual({});

    // The new account's change does not wait behind the old account's request.
    volumes.set(MERT, { gainPercent: 60, muted: false }, true);
    expect(send).toHaveBeenCalledTimes(2);
    expect(store.getState().volumes[MERT]?.gainPercent).toBe(60);
  });

  it("lands no refusal of an earlier activation of the same account (A, B, A; R2-07)", async () => {
    const store = activeStore("acc-1");
    const { volumes, send, answers } = sender(store);
    volumes.set(MERT, { gainPercent: 170, muted: false }, true);
    store.getState().activateAccount("acc-2");
    store.getState().activateAccount("acc-1");
    answers[0]?.reject({ code: "scoped_rejected" });
    await flush();
    expect(store.getState().volumes).toEqual({});
    expect(store.getState().failures).toEqual({});

    // The new activation's change does not wait behind the old one's request.
    volumes.set(MERT, { gainPercent: 60, muted: false }, true);
    expect(send).toHaveBeenCalledTimes(2);
    expect(store.getState().volumes[MERT]?.gainPercent).toBe(60);
  });
});
