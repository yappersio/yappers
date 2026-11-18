import { describe, expect, it } from "vitest";

import type { AppSnapshot } from "../../bridge/backend";
import { createCanonicalStore } from "../../state/canonical/canonicalStore";
import {
  createSnapshotCoordinator,
  type SnapshotCoordinatorDependencies,
} from "./snapshotCoordinator";

function snapshot(
  revision: number,
  account: AppSnapshot["account"] = {
    state: "uninitialized",
    pairing: null,
  },
): AppSnapshot {
  return {
    revision,
    backend: {
      storeOpen: true,
      schemaVersion: 20,
      supportedSchemaVersion: 20,
      contentStorageDegraded: false,
      network: { state: "waiting_for_account" },
      },
    account,
  };
}

function deferred<Value>() {
  let resolve!: (value: Value) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<Value>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

function harness(
  getSnapshot: SnapshotCoordinatorDependencies["getSnapshot"],
  extra: Partial<SnapshotCoordinatorDependencies> = {},
) {
  const store = createCanonicalStore();
  const order: string[] = [];
  const coordinator = createSnapshotCoordinator({
    store,
    async getSnapshot() {
      order.push("fetch");
      return getSnapshot();
    },
    errorCode(error) {
      if (typeof error === "object" && error !== null && "code" in error) {
        return String(error.code);
      }
      return "backend_unavailable";
    },
    ...extra,
  });
  return {
    store,
    order,
    coordinator,
    emit(revision: number) {
      coordinator.invalidate(revision);
    },
  };
}

async function settle() {
  for (let turn = 0; turn < 6; turn += 1) {
    await Promise.resolve();
  }
}

describe("snapshot coordinator", () => {
  it("waits for the account bind before the first snapshot and ends its notice after", async () => {
    const test = harness(async () => snapshot(1), {
      ready: async () => { test.order.push("bind"); },
      settled: () => { test.order.push("settled"); },
    });
    await test.coordinator.start();
    expect(test.order).toEqual(["bind", "fetch", "settled"]);
  });

  it("keeps schema rejection in startup error without inventing an account", async () => {
    const test = harness(async () => {
      throw { code: "store_schema_reset_required" };
    });
    await test.coordinator.start();
    expect(test.store.getState().loadState).toEqual({
      kind: "error", code: "store_schema_reset_required",
    });
    expect(test.store.getState().revision).toBe(-1);
  });
  it("fetches the initial snapshot", async () => {
    const test = harness(async () => snapshot(1));

    await test.coordinator.start();

    expect(test.order).toEqual(["fetch"]);
    expect(test.store.getState().revision).toBe(1);
  });

  it("ignores older and equal snapshots", () => {
    const store = createCanonicalStore();
    const accepted = snapshot(4);
    const equalButDifferent = snapshot(4, {
      state: "recovery_required",
      accountId: null,
      deviceId: null,
      deviceGeneration: null,
      backupPending: false,
    });

    expect(store.getState().acceptSnapshot(accepted)).toBe(true);
    expect(store.getState().acceptSnapshot(snapshot(3))).toBe(false);
    expect(store.getState().acceptSnapshot(equalButDifferent)).toBe(false);
    expect(store.getState().loadState).toEqual({
      kind: "ready",
      snapshot: accepted,
    });
  });

  it("coalesces nearby invalidations into one sufficient refresh", async () => {
    const refresh = deferred<AppSnapshot>();
    let fetchCount = 0;
    const test = harness(async () => {
      fetchCount += 1;
      return fetchCount === 1 ? snapshot(1) : refresh.promise;
    });
    await test.coordinator.start();

    test.emit(2);
    test.emit(3);
    refresh.resolve(snapshot(3));
    await settle();

    expect(fetchCount).toBe(2);
    expect(test.store.getState().revision).toBe(3);
  });

  it("retains refresh failure without discarding the accepted snapshot", async () => {
    let fetchCount = 0;
    const test = harness(async () => {
      fetchCount += 1;
      if (fetchCount === 1) {
        return snapshot(2);
      }
      throw { code: "state_unavailable" };
    });
    await test.coordinator.start();

    test.emit(3);
    await settle();

    expect(test.store.getState().loadState).toEqual({
      kind: "ready",
      snapshot: snapshot(2),
    });
    expect(test.store.getState().refreshState).toEqual({
      kind: "error",
      code: "state_unavailable",
    });
  });

  it("does not let a late failed startup overwrite a newer event snapshot", async () => {
    const startup = deferred<AppSnapshot>();
    let fetchCount = 0;
    const test = harness(async () => {
      fetchCount += 1;
      if (fetchCount === 1) {
        return startup.promise;
      }
      return snapshot(3);
    });
    const starting = test.coordinator.start();
    await settle();

    test.emit(3);
    await settle();
    startup.reject({ code: "store_unavailable" });
    await starting;

    expect(test.store.getState().loadState).toEqual({
      kind: "ready",
      snapshot: snapshot(3),
    });
    expect(test.store.getState().refreshState).toEqual({ kind: "idle" });
  });

  it("re-runs the full startup path and preserves the exact error code", async () => {
    let fetchCount = 0;
    const test = harness(async () => {
      fetchCount += 1;
      if (fetchCount === 1) {
        throw { code: "store_unavailable" };
      }
      return snapshot(5);
    });

    await test.coordinator.start();
    expect(test.store.getState().loadState).toEqual({
      kind: "error",
      code: "store_unavailable",
    });

    await test.coordinator.retryStartup();

    expect(test.order).toEqual(["fetch", "fetch"]);
    expect(test.store.getState().revision).toBe(5);
  });

  it("coalesces rapid startup retries into one request", async () => {
    const request = deferred<AppSnapshot>();
    const test = harness(() => request.promise);
    const first = test.coordinator.start();
    const second = test.coordinator.retryStartup();
    await settle();
    expect(test.order).toEqual(["fetch"]);
    request.resolve(snapshot(2));
    await Promise.all([first, second]);
    expect(test.store.getState().revision).toBe(2);
  });

  it("unlistens and ignores a late startup result after teardown", async () => {
    const request = deferred<AppSnapshot>();
    const test = harness(() => request.promise);
    const starting = test.coordinator.start();
    await settle();

    test.coordinator.stop();
    request.resolve(snapshot(9));
    await starting;

    expect(test.store.getState().revision).toBe(-1);
    expect(test.store.getState().loadState).toEqual({ kind: "loading" });
  });
});
