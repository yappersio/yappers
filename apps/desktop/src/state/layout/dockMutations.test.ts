import { describe, expect, it } from "vitest";

import type { PersistedEntityRef } from "../../shared/entities/EntityRef";
import { createDefaultUiLayout } from "./schema";
import {
  createDockFolder,
  moveDockEntity,
  moveDockEntityToFolder,
  nextDockFolderId,
  normalizeDockFolderLabel,
  pinDockEntity,
  removeDockEntityFromFolder,
  renameDockFolder,
  unpinDockEntity,
} from "./dockMutations";

const first: PersistedEntityRef = {
  kind: "device",
  deviceId: "first",
  deviceGeneration: 1,
};
const second: PersistedEntityRef = {
  kind: "device",
  deviceId: "second",
  deviceGeneration: 2,
};

describe("Dock layout intents", () => {
  it("pins, unpins, and reorders only inside the current flat group", () => {
    const document = createDefaultUiLayout("account-a");
    document.dock.order = [first, second];
    const pinned = pinDockEntity(document, second);
    expect(pinned.dock.pinned).toEqual([second]);
    expect(pinned.dock.order).toEqual([first]);
    expect(moveDockEntity(pinned, second, "down")).toBe(pinned);
    const unpinned = unpinDockEntity(pinned, second);
    expect(unpinned.dock.order).toEqual([second, first]);
    expect(moveDockEntity(unpinned, second, "down").dock.order).toEqual([
      first,
      second,
    ]);
  });

  it("uses explicit folder membership without duplicating refs", () => {
    const document = createDefaultUiLayout("account-a");
    document.dock.order = [first, second];
    const folderId = nextDockFolderId(document);
    const foldered = moveDockEntityToFolder(
      createDockFolder(document, folderId, "Group"),
      second,
      folderId,
    );
    expect(foldered.dock.order).toEqual([{ kind: "folder", folderId }, first]);
    expect(foldered.dock.folders[folderId].children).toEqual([second]);
    expect(removeDockEntityFromFolder(foldered, second).dock.order).toEqual([
      second,
      first,
    ]);
  });

  it("renames folders with bounded non-empty labels", () => {
    const document = createDefaultUiLayout("account-a");
    const foldered = moveDockEntityToFolder(
      createDockFolder(document, "close", "Close"),
      first,
      "close",
    );
    const renamed = renameDockFolder(foldered, "close", "  Friends  ");
    expect(renamed.dock.folders.close.label).toBe("Friends");
    expect(renameDockFolder(renamed, "close", "   ")).toBe(renamed);
    expect(
      renameDockFolder(renamed, "close", "x".repeat(80)).dock.folders.close
        .label,
    ).toHaveLength(64);
    expect(normalizeDockFolderLabel("  Friends  ")).toBe("Friends");
    expect(normalizeDockFolderLabel("   ")).toBeNull();
    expect(normalizeDockFolderLabel("Friends\u0000")).toBeNull();
    expect(normalizeDockFolderLabel("Friends\u007f")).toBeNull();
  });
});
