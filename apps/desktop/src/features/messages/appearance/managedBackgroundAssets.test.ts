import { describe, expect, it } from "vitest";

import {
  collectManagedBackgroundAssetIds,
  deleteManagedBackground,
  garbageCollectManagedBackgrounds,
  importManagedBackground,
  readManagedBackground,
  type ManagedBackgroundAsset,
  type ManagedBackgroundStorage,
  type ProcessedManagedBackground,
} from "./managedBackgroundAssets";
import { createDefaultUiLayout } from "../../../state/layout/schema";

describe("managed background assets", () => {
  it("rejects unsupported and oversized sources before decode", async () => {
    const storage = memoryStorage();
    const process = async () => processed("a");
    expect(
      await importManagedBackground(
        "account-a",
        fileLike("image/gif", 12),
        storage,
        process,
      ),
    ).toEqual({ status: "rejected", error: "unsupported-type" });
    expect(
      await importManagedBackground(
        "account-a",
        fileLike("image/png", 13 * 1024 * 1024),
        storage,
        process,
      ),
    ).toEqual({ status: "rejected", error: "source-too-large" });
    expect(storage.values.size).toBe(0);
  });

  it("classifies decode, dimension, and processed-output failures", async () => {
    const storage = memoryStorage();
    const source = fileLike("image/png", 12);
    for (const [message, expected] of [
      ["decode-failed", "decode-failed"],
      ["decode-timeout", "decode-timeout"],
      ["dimensions-too-large", "dimensions-too-large"],
      ["output-too-large", "output-too-large"],
    ] as const) {
      await expect(
        importManagedBackground("account-a", source, storage, async () => {
          throw new Error(message);
        }),
      ).resolves.toEqual({ status: "rejected", error: expected });
    }
    await expect(
      importManagedBackground("account-a", source, storage, async () => ({
        ...processed("wide"),
        width: 2_561,
      })),
    ).resolves.toEqual({ status: "rejected", error: "output-too-large" });
    expect(storage.values.size).toBe(0);
  });

  it("deduplicates processed content within an account and isolates accounts", async () => {
    const storage = memoryStorage();
    const process = async () => processed("same");
    const first = await importManagedBackground(
      "account-a",
      fileLike("image/png", 12),
      storage,
      process,
    );
    const duplicate = await importManagedBackground(
      "account-a",
      fileLike("image/jpeg", 24),
      storage,
      process,
    );
    const otherAccount = await importManagedBackground(
      "account-b",
      fileLike("image/webp", 24),
      storage,
      process,
    );
    expect(first.status).toBe("imported");
    expect(duplicate.status).toBe("duplicate");
    expect(otherAccount.status).toBe("imported");
    if (
      first.status !== "rejected" &&
      duplicate.status !== "rejected" &&
      otherAccount.status !== "rejected"
    ) {
      expect(duplicate.asset.assetId).toBe(first.asset.assetId);
      expect(otherAccount.asset.assetId).toBe(first.asset.assetId);
    }
    expect(storage.values.size).toBe(2);
  });

  it("reports corrupt data and never deletes a referenced asset", async () => {
    const storage = memoryStorage();
    const imported = await importManagedBackground(
      "account-a",
      fileLike("image/png", 12),
      storage,
      async () => processed("one"),
    );
    if (imported.status === "rejected") throw new Error(imported.error);
    expect(
      await deleteManagedBackground(
        "account-a",
        imported.asset.assetId,
        new Set([imported.asset.assetId]),
        storage,
      ),
    ).toBe(false);
    expect(
      await readManagedBackground(
        "account-a",
        imported.asset.assetId,
        storage,
      ),
    ).toMatchObject({ status: "ready" });
    imported.asset.main = new Blob([], { type: "image/webp" });
    expect(
      await readManagedBackground(
        "account-a",
        imported.asset.assetId,
        storage,
      ),
    ).toEqual({ status: "corrupt" });
  });

  it("garbage collects only unreferenced assets", async () => {
    const storage = memoryStorage();
    const first = await importedAsset(storage, "one");
    const second = await importedAsset(storage, "two");
    expect(
      await garbageCollectManagedBackgrounds(
        "account-a",
        new Set([first.assetId]),
        storage,
      ),
    ).toEqual([second.assetId]);
    expect(await storage.get("account-a", first.assetId)).not.toBeNull();
    expect(await storage.get("account-a", second.assetId)).toBeNull();
  });

  it("collects references without paths, bytes, or object URLs", () => {
    const document = createDefaultUiLayout("account-a");
    document.messages.classic.appearance.background = {
      kind: "managed-image",
      assetId: `asset-${"a".repeat(48)}`,
      fit: "cover",
      positionX: 0.5,
      positionY: 0.5,
      dim: 0.25,
      blur: 0,
      tint: "dark",
    };
    expect(collectManagedBackgroundAssetIds(document)).toEqual(
      new Set([`asset-${"a".repeat(48)}`]),
    );
    expect(JSON.stringify(document)).not.toMatch(
      /blob:|file:|\\\\|image\/webp/u,
    );
  });
});

function processed(content: string): ProcessedManagedBackground {
  return {
    mediaType: "image/webp",
    width: 640,
    height: 360,
    main: new Blob([content], { type: "image/webp" }),
    thumbnail: new Blob([`thumb-${content}`], { type: "image/webp" }),
  };
}

function fileLike(type: string, size: number): File {
  return { type, size } as File;
}

async function importedAsset(
  storage: ManagedBackgroundStorage,
  content: string,
): Promise<ManagedBackgroundAsset> {
  const result = await importManagedBackground(
    "account-a",
    fileLike("image/png", 12),
    storage,
    async () => processed(content),
  );
  if (result.status === "rejected") throw new Error(result.error);
  return result.asset;
}

function memoryStorage(): ManagedBackgroundStorage & {
  values: Map<string, ManagedBackgroundAsset>;
} {
  const values = new Map<string, ManagedBackgroundAsset>();
  const key = (accountId: string, assetId: string) =>
    `${accountId}:${assetId}`;
  return {
    values,
    async get(accountId, assetId) {
      return values.get(key(accountId, assetId)) ?? null;
    },
    async put(asset) {
      values.set(key(asset.accountId, asset.assetId), asset);
    },
    async list(accountId) {
      return [...values.values()].filter(
        (asset) => asset.accountId === accountId,
      );
    },
    async delete(accountId, assetId) {
      values.delete(key(accountId, assetId));
    },
  };
}
