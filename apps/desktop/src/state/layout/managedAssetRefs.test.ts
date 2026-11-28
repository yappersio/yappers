import { describe, expect, it } from "vitest";

import { createDefaultAppearance } from "./appearanceSchema";
import {
  collectAppearanceManagedBackgroundAssetIds,
  collectManagedBackgroundAssetIds,
} from "./managedAssetRefs";
import { createDefaultUiLayout } from "./schema";

describe("managed background references", () => {
  it("collects document references from every appearance ownership layer", () => {
    const document = createDefaultUiLayout("account-a");
    document.messages.defaults.appearance.background =
      managedBackground("defaults");
    document.messages.canvas.chats["dm:peer-a"] = {
      ...createDefaultAppearance(),
      background: managedBackground("canvas"),
    };

    expect(collectManagedBackgroundAssetIds(document)).toEqual(
      new Set([
        assetId("defaults"),
        assetId("canvas"),
      ]),
    );
  });

  it("collects full and partial layers without mutating their values", () => {
    const full = {
      ...createDefaultAppearance(),
      background: managedBackground("full"),
    };
    const partial = { background: managedBackground("partial") };
    const fullBefore = structuredClone(full);
    const partialBefore = structuredClone(partial);

    const fullIds = collectAppearanceManagedBackgroundAssetIds(full);
    const partialIds = collectAppearanceManagedBackgroundAssetIds(partial);
    fullIds.add(assetId("caller"));

    expect(fullIds).toEqual(
      new Set([assetId("full"), assetId("caller")]),
    );
    expect(partialIds).toEqual(new Set([assetId("partial")]));
    expect(collectAppearanceManagedBackgroundAssetIds(full)).toEqual(
      new Set([assetId("full")]),
    );
    expect(full).toEqual(fullBefore);
    expect(partial).toEqual(partialBefore);
  });
});

function managedBackground(seed: string) {
  return {
    kind: "managed-image" as const,
    assetId: assetId(seed),
    fit: "cover" as const,
    positionX: 0.5,
    positionY: 0.5,
    dim: 0.35,
    blur: 0,
    tint: "dark" as const,
  };
}

function assetId(seed: string): string {
  const hex = [...seed]
    .map((character) => character.charCodeAt(0).toString(16))
    .join("")
    .padEnd(48, "0")
    .slice(0, 48);
  return `asset-${hex}`;
}
