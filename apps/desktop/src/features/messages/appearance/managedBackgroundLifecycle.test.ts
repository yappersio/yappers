import { describe, expect, it } from "vitest";

import { createDefaultAppearance } from "../../../state/layout/appearanceSchema";
import {
  createManagedBackgroundLifecycle,
  type ManagedBackgroundLifecycleDependencies,
  type ManagedBackgroundSession,
} from "./managedBackgroundLifecycle";
import type {
  ManagedBackgroundAsset,
  ManagedBackgroundImportResult,
} from "./managedBackgroundAssets";

const accountA = "account-a";
const accountB = "account-b";
const sessionA = { accountId: accountA, sessionId: 1 };

describe("managed background lifecycle", () => {
  it("cleans restart leftovers before importing and leases the result", async () => {
    const fixture = lifecycleFixture({
      assets: [asset(accountA, "orphan")],
    });
    const opened = fixture.lifecycle.openSession(sessionA, emptyProtection());
    const imported = fixture.lifecycle.importForSession(
      sessionA,
      file("fresh"),
    );

    await expect(opened).resolves.toEqual({
      status: "ready",
      deletedAssetIds: ["orphan"],
    });
    const result = await imported;
    expect(result).toMatchObject({
      status: "imported",
      asset: { assetId: "fresh" },
    });
    expect(fixture.events).toEqual([
      "list:account-a",
      "delete:account-a:orphan",
      "import:account-a:fresh",
    ]);
    expect(fixture.assetIds(accountA)).toEqual(["fresh"]);
  });

  it("does not interleave cleanup with import and abandons a stale result", async () => {
    const importStarted = deferred<void>();
    const releaseImport = deferred<void>();
    const fixture = lifecycleFixture({
      rawImport: async (accountId, selectedFile) => {
        importStarted.resolve();
        await releaseImport.promise;
        const imported = asset(accountId, selectedFile.name);
        fixture.put(imported);
        return { status: "imported", asset: imported };
      },
    });
    await fixture.lifecycle.openSession(sessionA, emptyProtection());
    fixture.events.length = 0;

    const importing = fixture.lifecycle.importForSession(
      sessionA,
      file("stale"),
    );
    await importStarted.promise;
    const closing = fixture.lifecycle.closeSession(sessionA);
    expect(fixture.events).toEqual([]);

    releaseImport.resolve();
    await expect(importing).resolves.toEqual({ status: "abandoned" });
    await expect(closing).resolves.toMatchObject({ status: "ready" });
    expect(fixture.assetIds(accountA)).toEqual([]);
    expect(fixture.events).toEqual([
      "list:account-a",
      "delete:account-a:stale",
      "list:account-a",
    ]);
  });

  it("retries stale-import cleanup after a storage failure", async () => {
    const importStarted = deferred<void>();
    const releaseImport = deferred<void>();
    const fixture = lifecycleFixture({
      rawImport: async (accountId, selectedFile) => {
        importStarted.resolve();
        await releaseImport.promise;
        const imported = asset(accountId, selectedFile.name);
        fixture.put(imported);
        fixture.failListTimes(2);
        return { status: "imported", asset: imported };
      },
    });
    await fixture.lifecycle.openSession(sessionA, emptyProtection());
    const importing = fixture.lifecycle.importForSession(
      sessionA,
      file("stale-after-failure"),
    );
    await importStarted.promise;
    const closing = fixture.lifecycle.closeSession(sessionA);
    releaseImport.resolve();

    await expect(importing).resolves.toEqual({ status: "abandoned" });
    await closing;
    expect(fixture.assetIds(accountA)).toEqual(["stale-after-failure"]);
    await expect(
      fixture.lifecycle.openSession(sessionA, emptyProtection()),
    ).resolves.toMatchObject({ status: "ready" });
    expect(fixture.assetIds(accountA)).toEqual([]);
  });

  it("unions layout, active draft, and Undo protection", async () => {
    const protection = new Map<string, ReadonlySet<string> | null>([
      [accountA, new Set(["current", "draft", "undo"])],
    ]);
    const fixture = lifecycleFixture({
      assets: [
        asset(accountA, "current"),
        asset(accountA, "draft"),
        asset(accountA, "undo"),
        asset(accountA, "orphan"),
      ],
      protection,
    });

    await expect(
      fixture.lifecycle.openSession(sessionA, {
        draft: appearance("draft"),
        undo: { background: managedBackground("undo") },
      }),
    ).resolves.toEqual({
      status: "ready",
      deletedAssetIds: ["orphan"],
    });
    protection.set(accountA, new Set(["current"]));
    expect(fixture.assetIds(accountA)).toEqual([
      "current",
      "draft",
      "undo",
    ]);

    const imported = await fixture.lifecycle.importForSession(
      sessionA,
      file("blocked-no-token"),
    );
    expect(imported.status).toBe("imported");
    expect(
      fixture.lifecycle.updateSessionProtection(sessionA, {
        draft: appearance("blocked-no-token"),
        undo: null,
      }),
    ).toBe(true);
    if (imported.status !== "imported") throw new Error("expected_import");
    await imported.lease.release();
    await fixture.lifecycle.scheduleCleanup(accountA);
    expect(fixture.assetIds(accountA)).toContain("blocked-no-token");
  });

  it("hands import ownership to draft and operation before session close", async () => {
    const fixture = lifecycleFixture();
    await fixture.lifecycle.openSession(sessionA, emptyProtection());
    const imported = await fixture.lifecycle.importForSession(
      sessionA,
      file("draft"),
    );
    if (imported.status !== "imported") throw new Error("expected_import");
    expect(
      fixture.lifecycle.updateSessionProtection(sessionA, {
        draft: appearance("draft"),
        undo: null,
      }),
    ).toBe(true);
    await imported.lease.release();
    expect(fixture.assetIds(accountA)).toEqual(["draft"]);

    const acquired = fixture.lifecycle.acquireOperationFromSession(sessionA, [
      appearance("draft"),
    ]);
    expect(acquired.status).toBe("leased");
    if (acquired.status !== "leased") throw new Error("expected_lease");
    await fixture.lifecycle.closeSession(sessionA);
    expect(fixture.assetIds(accountA)).toEqual(["draft"]);
    await acquired.lease.release();
    expect(fixture.assetIds(accountA)).toEqual([]);
  });

  it("recomputes layout protection when a replacement operation settles", async () => {
    const protection = new Map<string, ReadonlySet<string> | null>([
      [accountA, new Set(["old"])],
    ]);
    const fixture = lifecycleFixture({
      assets: [asset(accountA, "old"), asset(accountA, "new")],
      protection,
    });
    await fixture.lifecycle.openSession(sessionA, {
      draft: appearance("old"),
      undo: null,
    });
    const imported = await fixture.lifecycle.importForSession(
      sessionA,
      file("new"),
    );
    if (imported.status !== "imported") throw new Error("expected_import");
    expect(
      fixture.lifecycle.updateSessionProtection(sessionA, {
        draft: appearance("new"),
        undo: appearance("old"),
      }),
    ).toBe(true);
    const acquired = fixture.lifecycle.acquireOperationFromSession(sessionA, [
      appearance("new"),
    ]);
    if (acquired.status !== "leased") throw new Error("expected_lease");
    await imported.lease.release();
    protection.set(accountA, new Set(["new"]));
    expect(
      fixture.lifecycle.updateSessionProtection(sessionA, {
        draft: appearance("new"),
        undo: null,
      }),
    ).toBe(true);

    await expect(acquired.lease.release()).resolves.toEqual({
      status: "ready",
      deletedAssetIds: ["old"],
    });
    expect(fixture.assetIds(accountA)).toEqual(["new"]);
  });

  it("rejects unproven refs without replacing the existing owner", async () => {
    const deleteStarted = deferred<void>();
    const releaseDelete = deferred<void>();
    const fixture = lifecycleFixture({
      assets: [
        asset(accountA, "owned"),
        asset(accountA, "unproven"),
      ],
      protection: new Map([[accountA, new Set(["owned"])]]),
      beforeDelete: async (_accountId, assetId) => {
        if (assetId !== "unproven") return;
        deleteStarted.resolve();
        await releaseDelete.promise;
      },
    });
    const opening = fixture.lifecycle.openSession(sessionA, {
      draft: appearance("owned"),
      undo: null,
    });
    await deleteStarted.promise;

    expect(
      fixture.lifecycle.updateSessionProtection(sessionA, {
        draft: appearance("unproven"),
        undo: null,
      }),
    ).toBe(false);
    expect(
      fixture.lifecycle.acquireOperationFromSession(sessionA, [
        appearance("unproven"),
      ]),
    ).toEqual({ status: "rejected" });
    releaseDelete.resolve();
    await opening;
    expect(fixture.assetIds(accountA)).toEqual(["owned"]);
    await fixture.lifecycle.scheduleCleanup(accountA);
    expect(fixture.assetIds(accountA)).toEqual(["owned"]);
  });

  it("rejects layout-null, session mismatch, and distinguishes empty operations", async () => {
    const fixture = lifecycleFixture({
      protection: new Map([
        [accountA, null],
        [accountB, new Set()],
      ]),
    });
    await expect(
      fixture.lifecycle.openSession(sessionA, {
        draft: appearance("unproven"),
        undo: null,
      }),
    ).resolves.toEqual({
      status: "unavailable",
      reason: "layout-not-ready",
    });
    expect(
      fixture.lifecycle.updateSessionProtection(sessionA, emptyProtection()),
    ).toBe(false);

    const sessionB: ManagedBackgroundSession = {
      accountId: accountB,
      sessionId: sessionA.sessionId,
    };
    await fixture.lifecycle.openSession(sessionB, emptyProtection());
    expect(
      fixture.lifecycle.acquireOperationFromSession(sessionA, []),
    ).toEqual({ status: "rejected" });
    expect(
      fixture.lifecycle.acquireOperationFromSession(sessionB, []),
    ).toEqual({ status: "empty" });
    expect(
      fixture.lifecycle.updateSessionProtection(sessionA, emptyProtection()),
    ).toBe(false);
  });

  it("fails closed after cleanup failure and recovers on later open", async () => {
    const fixture = lifecycleFixture({
      assets: [asset(accountA, "restart-orphan")],
    });
    fixture.failNextList();

    await expect(
      fixture.lifecycle.openSession(sessionA, emptyProtection()),
    ).resolves.toEqual({
      status: "unavailable",
      reason: "storage-failed",
    });
    await expect(
      fixture.lifecycle.importForSession(sessionA, file("blocked")),
    ).resolves.toEqual({
      status: "rejected",
      error: "storage-failed",
    });
    expect(fixture.events).not.toContain("import:account-a:blocked");

    await expect(
      fixture.lifecycle.openSession(sessionA, emptyProtection()),
    ).resolves.toEqual({
      status: "ready",
      deletedAssetIds: ["restart-orphan"],
    });
    await expect(
      fixture.lifecycle.importForSession(sessionA, file("recovered")),
    ).resolves.toMatchObject({ status: "imported" });
  });

  it("does not inspect or delete storage while layout protection is unavailable", async () => {
    const fixture = lifecycleFixture({
      assets: [asset(accountA, "unknown-owner")],
      protection: new Map([[accountA, null]]),
    });

    await expect(
      fixture.lifecycle.openSession(sessionA, emptyProtection()),
    ).resolves.toEqual({
      status: "unavailable",
      reason: "layout-not-ready",
    });
    await expect(
      fixture.lifecycle.importForSession(sessionA, file("blocked")),
    ).resolves.toEqual({ status: "abandoned" });
    expect(fixture.events).toEqual([]);
    expect(fixture.assetIds(accountA)).toEqual(["unknown-owner"]);
  });

  it("runs account queues independently while preserving account isolation", async () => {
    const importStarted = deferred<void>();
    const releaseImport = deferred<void>();
    const fixture = lifecycleFixture({
      assets: [asset(accountB, "b-orphan")],
      rawImport: async (accountId, selectedFile) => {
        if (accountId === accountA) {
          importStarted.resolve();
          await releaseImport.promise;
        }
        const imported = asset(accountId, selectedFile.name);
        fixture.put(imported);
        return { status: "imported", asset: imported };
      },
    });
    const sessionB = { accountId: accountB, sessionId: 1 };
    await fixture.lifecycle.openSession(sessionA, emptyProtection());
    await fixture.lifecycle.openSession(sessionB, emptyProtection());
    fixture.put(asset(accountB, "late-b-orphan"));

    const importingA = fixture.lifecycle.importForSession(
      sessionA,
      file("held-a"),
    );
    await importStarted.promise;
    await expect(
      fixture.lifecycle.scheduleCleanup(accountB),
    ).resolves.toMatchObject({
      status: "ready",
      deletedAssetIds: ["late-b-orphan"],
    });
    expect(fixture.assetIds(accountB)).toEqual([]);

    releaseImport.resolve();
    await expect(importingA).resolves.toMatchObject({
      status: "imported",
      asset: { accountId: accountA },
    });
    expect(fixture.assetIds(accountA)).toEqual(["held-a"]);
  });
});

function lifecycleFixture(options?: {
  assets?: ManagedBackgroundAsset[];
  protection?: Map<string, ReadonlySet<string> | null>;
  rawImport?: ManagedBackgroundLifecycleDependencies["rawImport"];
  beforeDelete?(accountId: string, assetId: string): Promise<void>;
}) {
  const assets = new Map<string, ManagedBackgroundAsset>();
  const events: string[] = [];
  let listFailuresRemaining = 0;
  for (const initial of options?.assets ?? []) {
    assets.set(key(initial.accountId, initial.assetId), initial);
  }
  const protection =
    options?.protection ??
    new Map<string, ReadonlySet<string> | null>([
      [accountA, new Set()],
      [accountB, new Set()],
    ]);
  const fixture = {
    events,
    put(value: ManagedBackgroundAsset) {
      assets.set(key(value.accountId, value.assetId), value);
    },
    assetIds(accountId: string) {
      return [...assets.values()]
        .filter((value) => value.accountId === accountId)
        .map((value) => value.assetId)
        .sort();
    },
    failNextList() {
      listFailuresRemaining = 1;
    },
    failListTimes(count: number) {
      listFailuresRemaining = count;
    },
    lifecycle: undefined as unknown as ReturnType<
      typeof createManagedBackgroundLifecycle
    >,
  };
  const defaultRawImport = async (
    accountId: string,
    selectedFile: File,
  ): Promise<ManagedBackgroundImportResult> => {
    events.push(`import:${accountId}:${selectedFile.name}`);
    const imported = asset(accountId, selectedFile.name);
    fixture.put(imported);
    return { status: "imported", asset: imported };
  };
  fixture.lifecycle = createManagedBackgroundLifecycle({
    storage: {
      async list(accountId) {
        events.push(`list:${accountId}`);
        if (listFailuresRemaining > 0) {
          listFailuresRemaining -= 1;
          throw new Error("list_failed");
        }
        return [...assets.values()].filter(
          (value) => value.accountId === accountId,
        );
      },
      async delete(accountId, assetId) {
        events.push(`delete:${accountId}:${assetId}`);
        await options?.beforeDelete?.(accountId, assetId);
        assets.delete(key(accountId, assetId));
      },
    },
    rawImport: options?.rawImport ?? defaultRawImport,
    getManagedAssetProtection: (accountId) =>
      protection.get(accountId) ?? null,
  });
  return fixture;
}

function emptyProtection() {
  return { draft: null, undo: null };
}

function appearance(assetId: string) {
  return {
    ...createDefaultAppearance(),
    background: managedBackground(assetId),
  };
}

function managedBackground(assetId: string) {
  return {
    kind: "managed-image" as const,
    assetId,
    fit: "cover" as const,
    positionX: 0.5,
    positionY: 0.5,
    dim: 0.35,
    blur: 0,
    tint: "dark" as const,
  };
}

function asset(accountId: string, assetId: string): ManagedBackgroundAsset {
  return {
    accountId,
    assetId,
    contentHash: "a".repeat(64),
    mediaType: "image/webp",
    width: 1,
    height: 1,
    main: new Blob(["main"], { type: "image/webp" }),
    thumbnail: new Blob(["thumb"], { type: "image/webp" }),
    createdAt: 1,
  };
}

function file(name: string): File {
  return { name } as File;
}

function key(accountId: string, assetId: string): string {
  return `${accountId}:${assetId}`;
}

function deferred<T>() {
  let resolve!: (value: T | PromiseLike<T>) => void;
  const promise = new Promise<T>((complete) => {
    resolve = complete;
  });
  return { promise, resolve };
}
