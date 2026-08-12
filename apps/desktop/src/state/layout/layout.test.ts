import { describe, expect, it } from "vitest";

import type { PersistedEntityRef } from "../../shared/entities/EntityRef";
import { createDefaultAppearance } from "./appearanceSchema";
import { migrateUiLayout } from "./migrations";
import { reorderDockEntity } from "./dockMutations";
import {
  commitMessagesCanvas,
  createMessagesCanvas,
} from "./messagesMutations";
import {
  reconcileLayoutEligibility,
  reconcileSpaceChannelEligibility,
} from "./reconcileLayout";
import {
  createDefaultUiLayout,
  parseUiLayoutDocument,
  UI_LAYOUT_MAX_BYTES,
  UI_LAYOUT_MAX_ENTITIES,
} from "./schema";
import type { UiLayoutStorage } from "./storageAdapter";
import { lastSpaceChannel, rememberSpaceChannel } from "./spacesMutations";
import { createUiLayoutStore } from "./uiLayoutStore";

const ayse: PersistedEntityRef = { kind: "contact", accountId: "ayse" };
const deniz: PersistedEntityRef = { kind: "contact", accountId: "deniz" };
const space: PersistedEntityRef = { kind: "space", spaceId: "space-a" };
const device: PersistedEntityRef = {
  kind: "device",
  deviceId: "device-a",
  deviceGeneration: 2,
};

describe("Dock committed reorder", () => {
  it("reorders only within one canonical lane and increments once", () => {
    const document = createDefaultUiLayout("account-a");
    document.dock.pinned = [ayse, deniz];
    document.dock.order = [device];
    const reordered = reorderDockEntity(document, deniz, ayse);
    expect(reordered.dock.pinned).toEqual([deniz, ayse]);
    expect(reordered.layoutRevision).toBe(1);
    expect(reorderDockEntity(reordered, deniz, device)).toBe(reordered);
  });
});

describe("UI layout schema", () => {
  it("accepts only account-bound stable entity refs", () => {
    const valid = createDefaultUiLayout("account-a");
    valid.dock.order = [ayse, space, device];
    expect(parseUiLayoutDocument(valid, "account-a")).toEqual(valid);
    expect(parseUiLayoutDocument(valid, "account-b")).toBeNull();
    expect(
      parseUiLayoutDocument(
        {
          ...valid,
          dock: {
            ...valid.dock,
            order: [{ kind: "home" }],
          },
        },
        "account-a",
      ),
    ).toBeNull();
  });

  it("rejects malformed or duplicate Space navigation state", () => {
    const valid = createDefaultUiLayout("account-a");
    valid.spaces.recentChannels = [
      { spaceId: "space-a", channelId: "general" },
    ];
    expect(
      parseUiLayoutDocument(
        {
          ...valid,
          spaces: {
            recentChannels: [
              ...valid.spaces.recentChannels,
              { spaceId: "space-a", channelId: "random" },
            ],
          },
        },
        "account-a",
      ),
    ).toBeNull();
    expect(
      parseUiLayoutDocument(
        {
          ...valid,
          spaces: { ...valid.spaces, unsupported: true },
        },
        "account-a",
      ),
    ).toBeNull();
  });

  it("migrates the bounded v0 dock shape into schema v4", () => {
    const migrated = migrateUiLayout(
      {
        schemaVersion: 0,
        accountId: "account-a",
        dock: {
          pinned: [ayse],
          order: [device],
          folders: {},
          preferences: { placement: "left", density: "comfortable" },
        },
      },
      "account-a",
    );
    expect(migrated).toMatchObject({
      migrated: true,
      document: {
        schemaVersion: 4,
        accountId: "account-a",
        layoutRevision: 1,
        messages: {
          lastDestination: { type: "classic" },
          canvasOrder: [],
          canvases: {},
        },
        spaces: { recentChannels: [] },
      },
    });
  });

  it("preserves schema v1 Dock semantics and writes one v4 replacement", async () => {
    const v1 = {
      schemaVersion: 1,
      accountId: "account-a",
      layoutRevision: 18,
      dock: {
        pinned: [ayse],
        order: [{ kind: "folder", folderId: "close" }, device],
        folders: {
          close: { label: "Close circle", children: [deniz] },
        },
        preferences: { placement: "left", density: "compact" },
      },
    } as const;
    const storage = createMemoryStorage();
    storage.values.set("account-a", JSON.stringify(v1));
    const store = createUiLayoutStore(storage);
    await store.getState().hydrate("account-a");
    expect(store.getState().document).toMatchObject({
      schemaVersion: 4,
      layoutRevision: 19,
      dock: v1.dock,
      messages: {
        lastDestination: { type: "classic" },
        classic: { lastAccountId: null },
        canvasOrder: [],
        canvases: {},
      },
      spaces: { recentChannels: [] },
    });
    expect(storage.replacements).toBe(1);
    expect(JSON.parse(storage.values.get("account-a")!)).toEqual(
      store.getState().document,
    );
    expect(
      migrateUiLayout(store.getState().document, "account-a"),
    ).toMatchObject({ migrated: false });
  });

  it("preserves schema v2 Messages semantics and writes one v4 replacement", async () => {
    const current = createDefaultUiLayout("account-a");
    const v2 = {
      schemaVersion: 2,
      accountId: "account-a",
      layoutRevision: 7,
      dock: current.dock,
      messages: {
        ...current.messages,
        classic: {
          ...current.messages.classic,
          lastAccountId: "ayse",
        },
      },
    } as const;
    const storage = createMemoryStorage();
    storage.values.set("account-a", JSON.stringify(v2));
    const store = createUiLayoutStore(storage);

    await store.getState().hydrate("account-a");

    expect(store.getState().document).toMatchObject({
      schemaVersion: 4,
      layoutRevision: 8,
      dock: v2.dock,
      messages: v2.messages,
      spaces: { recentChannels: [] },
    });
    expect(storage.replacements).toBe(1);
  });

  it("preserves schema v3 layout semantics and writes one v4 replacement", async () => {
    const current = createDefaultUiLayout("account-a");
    const v3 = {
      ...current,
      schemaVersion: 3,
      layoutRevision: 11,
    } as const;
    const storage = createMemoryStorage();
    storage.values.set("account-a", JSON.stringify(v3));
    const store = createUiLayoutStore(storage);

    await store.getState().hydrate("account-a");

    expect(store.getState().document).toEqual({
      ...current,
      schemaVersion: 4,
      layoutRevision: 12,
    });
    expect(storage.replacements).toBe(1);
  });

  it("does not backport Space channel panels into schema v3", () => {
    const current = createDefaultUiLayout("account-a");
    current.messages.canvasOrder = ["canvas-a"];
    current.messages.canvases["canvas-a"] = {
      name: "Invalid backport",
      focusedPanelId: "panel-space",
      appearance: createDefaultAppearance(),
      root: { type: "panel", instanceId: "panel-space" },
      panels: {
        "panel-space": {
          kind: "space-channel",
          source: { spaceId: "space-a", channelId: "general" },
          appearanceOverrides: {},
        },
      },
    };
    expect(
      migrateUiLayout({ ...current, schemaVersion: 3 }, "account-a"),
    ).toBeNull();
  });

  it("rejects invalid and oversized persisted data", async () => {
    expect(migrateUiLayout({ schemaVersion: 99 }, "account-a")).toBeNull();
    const storage = createMemoryStorage();
    storage.values.set("account-a", "{invalid");
    const store = createUiLayoutStore(storage);
    await store.getState().hydrate("account-a");
    expect(store.getState().document).toEqual(createDefaultUiLayout("account-a"));
    expect(storage.values.get("account-a")).toBe(
      JSON.stringify(createDefaultUiLayout("account-a")),
    );

    storage.values.set("account-b", "x".repeat(UI_LAYOUT_MAX_BYTES + 1));
    await store.getState().hydrate("account-b");
    expect(store.getState().document).toEqual(createDefaultUiLayout("account-b"));
  });
});

describe("layout eligibility reconciliation", () => {
  it("removes ineligible refs from pinned, order, and folders", () => {
    const document = createDefaultUiLayout("account-a");
    document.dock.pinned = [ayse];
    document.dock.order = [deniz, { kind: "folder", folderId: "close" }];
    document.dock.folders.close = { label: "Close", children: [device] };
    const result = reconcileLayoutEligibility(document, [deniz]);
    expect(result.dock.pinned).toEqual([]);
    expect(result.dock.order).toEqual([deniz]);
    expect(result.dock.folders.close).toBeUndefined();
  });

  it("adds newly eligible refs to Unpinned deterministically", () => {
    const document = createDefaultUiLayout("account-a");
    document.dock.order = [deniz];
    const result = reconcileLayoutEligibility(document, [deniz, device, ayse]);
    expect(result.dock.order).toEqual([ayse, device, deniz]);
  });

  it("preserves stable order when only current metadata changes", () => {
    const document = createDefaultUiLayout("account-a");
    document.dock.order = [deniz, ayse];
    expect(reconcileLayoutEligibility(document, [ayse, deniz])).toBe(document);
  });

  it("preserves Space state while Space eligibility is not loaded", () => {
    const document = createDefaultUiLayout("account-a");
    document.dock.order = [space, { kind: "space", spaceId: "space-b" }];
    document.spaces.recentChannels = [
      { spaceId: "space-a", channelId: "general" },
      { spaceId: "space-b", channelId: "random" },
    ];

    const result = reconcileLayoutEligibility(document, []);

    expect(result).toBe(document);
  });

  it("removes Space state only from an authoritative eligibility result", () => {
    const document = createDefaultUiLayout("account-a");
    document.dock.order = [space, { kind: "space", spaceId: "space-b" }];
    document.spaces.recentChannels = [
      { spaceId: "space-a", channelId: "general" },
      { spaceId: "space-b", channelId: "random" },
    ];

    const result = reconcileLayoutEligibility(document, [], ["space-a"]);

    expect(result.dock.order).toEqual([space]);
    expect(result.spaces.recentChannels).toEqual([
      { spaceId: "space-a", channelId: "general" },
    ]);
    expect(result.layoutRevision).toBe(document.layoutRevision + 1);
  });

  it("removes Space panels only after authoritative membership loss", () => {
    let document = createMessagesCanvas(
      createDefaultUiLayout("account-a"),
      "canvas-a",
      "Alpha",
    );
    const canvas = document.messages.canvases["canvas-a"];
    document = commitMessagesCanvas(document, "canvas-a", canvas, {
      ...canvas,
      focusedPanelId: "panel-space",
      panels: {
        "panel-space": {
          kind: "space-channel",
          source: { spaceId: "space-a", channelId: "general" },
          appearanceOverrides: {},
        },
      },
      root: { type: "panel", instanceId: "panel-space" },
    });

    expect(reconcileLayoutEligibility(document, [])).toBe(document);
    const result = reconcileLayoutEligibility(document, [], []);
    expect(result.messages.canvases["canvas-a"]).toMatchObject({
      focusedPanelId: null,
      panels: {},
      root: null,
    });
  });

  it("removes an archived channel from every Canvas atomically", () => {
    let document = createMessagesCanvas(
      createDefaultUiLayout("account-a"),
      "canvas-a",
      "Alpha",
    );
    document = createMessagesCanvas(document, "canvas-b", "Beta");
    for (const canvasId of ["canvas-a", "canvas-b"]) {
      const canvas = document.messages.canvases[canvasId];
      document = commitMessagesCanvas(document, canvasId, canvas, {
        ...canvas,
        focusedPanelId: `panel-${canvasId}`,
        panels: {
          [`panel-${canvasId}`]: {
            kind: "space-channel",
            source: { spaceId: "space-a", channelId: "archived" },
            appearanceOverrides: {},
          },
        },
        root: { type: "panel", instanceId: `panel-${canvasId}` },
      });
    }
    const beforeRevision = document.layoutRevision;

    const result = reconcileSpaceChannelEligibility(
      document,
      "space-a",
      new Set(["general"]),
    );

    expect(result.layoutRevision).toBe(beforeRevision + 1);
    expect(result.messages.canvases["canvas-a"].panels).toEqual({});
    expect(result.messages.canvases["canvas-b"].panels).toEqual({});
    expect(parseUiLayoutDocument(result, "account-a")).toEqual(result);
    expect(
      reconcileSpaceChannelEligibility(
        result,
        "space-a",
        new Set(["../invalid"]),
      ),
    ).toBe(result);
  });

  it("forgets the last channel when a ready Space has no active channels", () => {
    const document = rememberSpaceChannel(
      createDefaultUiLayout("account-a"),
      "space-a",
      "archived",
    );

    const result = reconcileSpaceChannelEligibility(
      document,
      "space-a",
      new Set(),
    );

    expect(lastSpaceChannel(result, "space-a")).toBeNull();
    expect(result.layoutRevision).toBe(document.layoutRevision + 1);
    expect(parseUiLayoutDocument(result, "account-a")).toEqual(result);
  });

  it("keeps reconciliation output bounded and reparseable", () => {
    const document = createDefaultUiLayout("account-a");
    const contacts: PersistedEntityRef[] = Array.from(
      { length: UI_LAYOUT_MAX_ENTITIES + 1 },
      (_, index) => ({ kind: "contact", accountId: `account-${index}` }),
    );

    const result = reconcileLayoutEligibility(document, contacts);

    expect(result.dock.order).toHaveLength(UI_LAYOUT_MAX_ENTITIES);
    expect(parseUiLayoutDocument(result, "account-a")).toEqual(result);
  });

  it("does not make reconciliation state unsafe at max revision", () => {
    const document = createDefaultUiLayout("account-a");
    document.layoutRevision = Number.MAX_SAFE_INTEGER;

    expect(reconcileLayoutEligibility(document, [ayse])).toBe(document);
    expect(parseUiLayoutDocument(document, "account-a")).toEqual(document);
  });

  it("removes ineligible panels from every Canvas and normalizes geometry", () => {
    let document = createMessagesCanvas(
      createDefaultUiLayout("account-a"),
      "canvas-a",
      "Alpha",
    );
    const canvas = document.messages.canvases["canvas-a"];
    document = commitMessagesCanvas(document, "canvas-a", canvas, {
      ...canvas,
      focusedPanelId: "panel-deniz",
      panels: {
        "panel-ayse": conversationPanel("ayse"),
        "panel-deniz": conversationPanel("deniz"),
      },
      root: {
        type: "axis",
        axis: "row",
        weights: [0.4, 0.6],
        children: [
          { type: "panel", instanceId: "panel-ayse" },
          { type: "panel", instanceId: "panel-deniz" },
        ],
      },
    });
    const result = reconcileLayoutEligibility(document, [ayse]);
    expect(result.messages.canvases["canvas-a"]).toMatchObject({
      focusedPanelId: "panel-ayse",
      panels: { "panel-ayse": conversationPanel("ayse") },
      root: { type: "panel", instanceId: "panel-ayse" },
    });
    expect(result.layoutRevision).toBe(document.layoutRevision + 1);
  });
});

describe("account-scoped layout store", () => {
  it("exposes managed asset protection only for the ready exact account", async () => {
    const storage = createMemoryStorage();
    const store = createUiLayoutStore(storage);

    expect(store.getState().getManagedAssetProtection("account-a")).toBeNull();
    await store.getState().hydrate("account-a");
    await store.getState().commitAppearance(
      { scope: "classic", accountId: "account-a" },
      {
        ...createDefaultAppearance(),
        background: managedBackground("current"),
      },
    );
    const documentBefore = structuredClone(store.getState().document);
    const protection = store
      .getState()
      .getManagedAssetProtection("account-a");

    expect(protection).toEqual(new Set([assetId("current")]));
    expect(store.getState().getManagedAssetProtection("account-b")).toBeNull();
    (protection as Set<string>).add(assetId("caller"));
    expect(store.getState().getManagedAssetProtection("account-a")).toEqual(
      new Set([assetId("current")]),
    );
    expect(store.getState().document).toEqual(documentBefore);

    const readStarted = deferred<void>();
    const releaseRead = deferred<void>();
    const read = storage.read.bind(storage);
    storage.read = async (accountId) => {
      if (accountId === "account-b") {
        readStarted.resolve();
        await releaseRead.promise;
      }
      return read(accountId);
    };
    const switched = store.getState().hydrate("account-b");
    await readStarted.promise;
    expect(store.getState().getManagedAssetProtection("account-a")).toBeNull();
    expect(store.getState().getManagedAssetProtection("account-b")).toBeNull();
    releaseRead.resolve();
    await switched;
    expect(store.getState().getManagedAssetProtection("account-b")).toEqual(
      new Set(),
    );
  });

  it("protects failed-write assets until retry transfers them to current state", async () => {
    const storage = createMemoryStorage();
    const store = createUiLayoutStore(storage);
    await store.getState().hydrate("account-a");
    await store.getState().commitAppearance(
      { scope: "classic", accountId: "account-a" },
      {
        ...createDefaultAppearance(),
        background: managedBackground("current"),
      },
    );
    storage.failNextReplacement = true;
    const failure = await store.getState().commitAppearance(
      { scope: "classic", accountId: "account-a" },
      {
        ...createDefaultAppearance(),
        background: managedBackground("pending"),
      },
    );

    expect(failure).toMatchObject({
      status: "failed",
      retryToken: expect.stringMatching(/^ui-layout-retry-\d+$/u),
    });
    expect(store.getState().getManagedAssetProtection("account-a")).toEqual(
      new Set([assetId("current"), assetId("pending")]),
    );

    storage.failNextReplacement = true;
    await expect(store.getState().retryWrite()).resolves.toMatchObject({
      status: "failed",
      retryToken:
        failure.status === "failed" ? failure.retryToken : undefined,
    });
    expect(store.getState().getManagedAssetProtection("account-a")).toEqual(
      new Set([assetId("current"), assetId("pending")]),
    );

    await expect(store.getState().retryWrite()).resolves.toMatchObject({
      status: "committed",
      retryToken:
        failure.status === "failed" ? failure.retryToken : undefined,
    });
    expect(store.getState().getManagedAssetProtection("account-a")).toEqual(
      new Set([assetId("pending")]),
    );
  });

  it("reports unavailable before hydration", async () => {
    const store = createUiLayoutStore(createMemoryStorage());

    await expect(
      store.getState().createCanvas("canvas-a", "Alpha"),
    ).resolves.toEqual({ status: "unavailable", reason: "not_ready" });
    await expect(store.getState().reset()).resolves.toEqual({
      status: "unavailable",
      reason: "not_ready",
    });
  });

  it("reports committed and explicit no-op mutations", async () => {
    const store = createUiLayoutStore(createMemoryStorage());
    await store.getState().hydrate("account-a");

    await expect(
      store.getState().createCanvas("canvas-a", "Alpha"),
    ).resolves.toEqual({ status: "committed" });
    await expect(
      store.getState().createCanvas("canvas-a", "Alpha"),
    ).resolves.toEqual({ status: "noop", reason: "already_applied" });
  });

  it("rejects a stale Canvas replacement instead of overwriting a newer mutation", async () => {
    const store = createUiLayoutStore(createMemoryStorage());
    await store.getState().hydrate("account-a");
    await store.getState().createCanvas("canvas-a", "Alpha");
    const expected = store.getState().document!.messages.canvases["canvas-a"];
    const appearance = store.getState().commitAppearance(
      { scope: "canvas", accountId: "account-a", canvasId: "canvas-a" },
      { ...expected.appearance, material: "soft-glass" },
    );
    const staleLayout = store.getState().commitCanvas(
      "canvas-a",
      expected,
      {
        ...expected,
        focusedPanelId: "panel-a",
        panels: { "panel-a": conversationPanel("peer-a") },
        root: { type: "panel", instanceId: "panel-a" },
      },
    );

    await expect(appearance).resolves.toEqual({ status: "committed" });
    await expect(staleLayout).resolves.toEqual({
      status: "noop",
      reason: "already_applied",
    });
    expect(store.getState().document?.messages.canvases["canvas-a"]).toMatchObject({
      appearance: { material: "soft-glass" },
      focusedPanelId: null,
      panels: {},
      root: null,
    });
  });

  it("clears the previous account before a switched account read resolves", async () => {
    const storage = createMemoryStorage();
    storage.values.set(
      "account-a",
      JSON.stringify({
        ...createDefaultUiLayout("account-a"),
        dock: {
          ...createDefaultUiLayout("account-a").dock,
          order: [ayse],
        },
      }),
    );
    const store = createUiLayoutStore(storage);
    await store.getState().hydrate("account-a");
    expect(store.getState().document?.dock.order).toEqual([ayse]);

    const pending = store.getState().hydrate("account-b");
    expect(store.getState()).toMatchObject({
      accountId: "account-b",
      document: null,
      hydration: "loading",
    });
    await pending;
    expect(store.getState().document).toEqual(createDefaultUiLayout("account-b"));
  });

  it("atomically replaces reconciled and reset documents", async () => {
    const storage = createMemoryStorage();
    const store = createUiLayoutStore(storage);
    await store.getState().hydrate("account-a");
    await store.getState().reconcile([ayse]);
    expect(JSON.parse(storage.values.get("account-a")!)).toMatchObject({
      dock: { order: [ayse] },
    });
    await expect(store.getState().reset()).resolves.toEqual({
      status: "committed",
    });
    expect(store.getState().document).toEqual(createDefaultUiLayout("account-a"));
  });

  it("reports reset failure and retries the typed default document", async () => {
    const storage = createMemoryStorage();
    const store = createUiLayoutStore(storage);
    await store.getState().hydrate("account-a");
    await store.getState().createCanvas("canvas-a", "Alpha");
    const committed = store.getState().document;
    storage.failNextReplacement = true;

    const failure = await store.getState().reset();
    expect(failure).toMatchObject({
      status: "failed",
      error: { code: "ui_layout_write_failed" },
    });
    if (failure.status !== "failed") throw new Error("expected_failure");
    expect(failure.retryToken).toMatch(/^ui-layout-retry-\d+$/u);
    expect(store.getState()).toMatchObject({
      document: committed,
      errorCode: "ui_layout_write_failed",
    });
    expect(storage.values.get("account-a")).toBe(JSON.stringify(committed));
    await expect(store.getState().retryWrite()).resolves.toEqual({
      status: "committed",
      retryToken: failure.retryToken,
    });
    expect(store.getState().document).toEqual(createDefaultUiLayout("account-a"));
  });

  it("keeps committed memory stable after a failed write and retries typed data", async () => {
    const storage = createMemoryStorage();
    const store = createUiLayoutStore(storage);
    await store.getState().hydrate("account-a");
    const committed = store.getState().document;
    storage.failNextReplacement = true;

    const failure = await store
      .getState()
      .createCanvas("canvas-a", "Alpha");
    expect(failure).toMatchObject({
      status: "failed",
      error: { code: "ui_layout_write_failed" },
    });
    if (failure.status !== "failed") throw new Error("expected_failure");
    expect(failure.retryToken).toMatch(/^ui-layout-retry-\d+$/u);
    expect(store.getState()).toMatchObject({
      document: committed,
      errorCode: "ui_layout_write_failed",
    });
    expect(store.getState().document?.messages.canvasOrder).toEqual([]);

    await expect(store.getState().retryWrite()).resolves.toEqual({
      status: "committed",
      retryToken: failure.retryToken,
    });
    expect(store.getState().errorCode).toBeNull();
    expect(store.getState().document?.messages.canvasOrder).toEqual([
      "canvas-a",
    ]);
    expect(JSON.parse(storage.values.get("account-a")!)).toEqual(
      store.getState().document,
    );
  });

  it("does not retry another operation's failed write with a stale token", async () => {
    const storage = createMemoryStorage();
    const store = createUiLayoutStore(storage);
    await store.getState().hydrate("account-a");
    storage.failNextReplacement = true;
    const failure = await store.getState().createCanvas("canvas-a", "Alpha");
    if (failure.status !== "failed" || failure.retryToken === undefined) {
      throw new Error("expected_retryable_failure");
    }
    const replacementsBefore = storage.replacements;

    const unrelatedToken =
      failure.retryToken === "ui-layout-retry-0"
        ? "ui-layout-retry-1"
        : "ui-layout-retry-0";
    await expect(store.getState().retryWrite(unrelatedToken)).resolves.toEqual({
      status: "unavailable",
      reason: "superseded",
    });
    expect(storage.replacements).toBe(replacementsBefore);
    expect(store.getState().document?.messages.canvasOrder).toEqual([]);

    await expect(store.getState().retryWrite(failure.retryToken)).resolves.toEqual({
      status: "committed",
      retryToken: failure.retryToken,
    });
  });

  it("drops a failed write when the account changes", async () => {
    const storage = createMemoryStorage();
    const store = createUiLayoutStore(storage);
    await store.getState().hydrate("account-a");
    storage.failNextReplacement = true;
    await expect(
      store.getState().createCanvas("canvas-a", "Alpha"),
    ).resolves.toMatchObject({ status: "failed" });
    await store.getState().hydrate("account-b");
    await expect(store.getState().retryWrite()).resolves.toEqual({
      status: "noop",
      reason: "already_applied",
    });
    expect(store.getState().accountId).toBe("account-b");
    expect(store.getState().document?.messages.canvasOrder).toEqual([]);
    expect(storage.values.get("account-a")).toBe(
      JSON.stringify(createDefaultUiLayout("account-a")),
    );
  });

  it("keeps a pending failed write typed until retry succeeds", async () => {
    const storage = createMemoryStorage();
    const store = createUiLayoutStore(storage);
    await store.getState().hydrate("account-a");
    storage.failNextReplacement = true;
    const failure = await store
      .getState()
      .createCanvas("canvas-a", "Alpha");
    expect(failure).toMatchObject({
      status: "failed",
      retryToken: expect.stringMatching(/^ui-layout-retry-\d+$/u),
    });
    if (failure.status !== "failed") throw new Error("expected_failure");

    await expect(
      store.getState().renameCanvas("canvas-a", "Renamed"),
    ).resolves.toEqual({
      status: "failed",
      error: { code: "ui_layout_write_failed" },
    });
    storage.failNextReplacement = true;
    await expect(store.getState().retryWrite()).resolves.toEqual({
      status: "failed",
      error: { code: "ui_layout_write_failed" },
      retryToken: failure.retryToken,
    });
    expect(store.getState().errorCode).toBe("ui_layout_write_failed");
    await expect(store.getState().retryWrite()).resolves.toEqual({
      status: "committed",
      retryToken: failure.retryToken,
    });
    expect(store.getState().document?.messages.canvasOrder).toEqual([
      "canvas-a",
    ]);
  });

  it("gives retry identity only to the mutation whose deferred write failed", async () => {
    const storage = createMemoryStorage();
    const store = createUiLayoutStore(storage);
    await store.getState().hydrate("account-a");
    const writeStarted = deferred<void>();
    const releaseWrite = deferred<void>();
    const replace = storage.replace.bind(storage);
    let deferFailure = true;
    storage.replace = async (accountId, value) => {
      if (deferFailure) {
        deferFailure = false;
        writeStarted.resolve();
        await releaseWrite.promise;
        throw new Error("deferred_write_failed");
      }
      await replace(accountId, value);
    };

    const unrelated = store
      .getState()
      .createCanvas("canvas-a", "Alpha");
    await writeStarted.promise;
    const appearance = store.getState().commitAppearance(
      { scope: "classic", accountId: "account-a" },
      {
        ...createDefaultAppearance(),
        material: "soft-glass",
      },
    );
    releaseWrite.resolve();

    const unrelatedResult = await unrelated;
    expect(unrelatedResult).toMatchObject({ status: "failed" });
    if (unrelatedResult.status !== "failed") {
      throw new Error("expected_failure");
    }
    expect(unrelatedResult.retryToken).toMatch(
      /^ui-layout-retry-\d+$/u,
    );
    const blockedAppearance = await appearance;
    expect(blockedAppearance).toEqual({
      status: "failed",
      error: { code: "ui_layout_write_failed" },
    });
    await expect(store.getState().retryWrite()).resolves.toEqual({
      status: "committed",
      retryToken: unrelatedResult.retryToken,
    });
    await expect(
      store.getState().commitAppearance(
        { scope: "classic", accountId: "account-a" },
        {
          ...createDefaultAppearance(),
          material: "soft-glass",
        },
      ),
    ).resolves.toEqual({ status: "committed" });
  });

  it("commits canonical full appearance layers for fresh Classic and Canvas targets", async () => {
    const store = createUiLayoutStore(createMemoryStorage());
    await store.getState().hydrate("account-a");
    await store.getState().createCanvas("canvas-a", "Alpha");
    const appearance = {
      ...createDefaultAppearance(),
      frameTint: "accent" as const,
    };

    await expect(
      store.getState().commitAppearance(
        { scope: "classic", accountId: "account-a" },
        appearance,
      ),
    ).resolves.toEqual({ status: "committed" });
    await expect(
      store.getState().commitAppearance(
        {
          scope: "canvas",
          accountId: "account-a",
          canvasId: "canvas-a",
        },
        appearance,
      ),
    ).resolves.toEqual({ status: "committed" });
    expect(store.getState().document?.messages).toMatchObject({
      classic: { appearance },
      canvases: { "canvas-a": { appearance } },
    });
  });

  it("reports superseded when account changes during a durable write", async () => {
    const storage = createMemoryStorage();
    storage.values.set(
      "account-b",
      JSON.stringify(createDefaultUiLayout("account-b")),
    );
    const store = createUiLayoutStore(storage);
    await store.getState().hydrate("account-a");
    const writeStarted = deferred<void>();
    const releaseWrite = deferred<void>();
    const replace = storage.replace.bind(storage);
    storage.replace = async (accountId, value) => {
      if (accountId === "account-a") {
        writeStarted.resolve();
        await releaseWrite.promise;
      }
      await replace(accountId, value);
    };

    const pending = store.getState().createCanvas("canvas-a", "Alpha");
    await writeStarted.promise;
    await store.getState().hydrate("account-b");
    releaseWrite.resolve();

    await expect(pending).resolves.toEqual({
      status: "unavailable",
      reason: "superseded",
    });
    expect(store.getState().accountId).toBe("account-b");
    expect(store.getState().document).toEqual(createDefaultUiLayout("account-b"));
  });

  it("reports reset superseded when account changes during replacement", async () => {
    const storage = createMemoryStorage();
    storage.values.set(
      "account-b",
      JSON.stringify(createDefaultUiLayout("account-b")),
    );
    const store = createUiLayoutStore(storage);
    await store.getState().hydrate("account-a");
    const writeStarted = deferred<void>();
    const releaseWrite = deferred<void>();
    const replace = storage.replace.bind(storage);
    storage.replace = async (accountId, value) => {
      if (accountId === "account-a") {
        writeStarted.resolve();
        await releaseWrite.promise;
      }
      await replace(accountId, value);
    };

    const pending = store.getState().reset();
    await writeStarted.promise;
    await store.getState().hydrate("account-b");
    releaseWrite.resolve();

    await expect(pending).resolves.toEqual({
      status: "unavailable",
      reason: "superseded",
    });
    expect(store.getState().accountId).toBe("account-b");
    expect(store.getState().document).toEqual(createDefaultUiLayout("account-b"));
  });
});

function createMemoryStorage(): UiLayoutStorage & {
  values: Map<string, string>;
  replacements: number;
  failNextReplacement: boolean;
} {
  const values = new Map<string, string>();
  return {
    values,
    replacements: 0,
    failNextReplacement: false,
    async read(accountId) {
      const value = values.get(accountId) ?? null;
      return value !== null && new TextEncoder().encode(value).byteLength > UI_LAYOUT_MAX_BYTES
        ? null
        : value;
    },
    async replace(accountId, value) {
      this.replacements += 1;
      if (this.failNextReplacement) {
        this.failNextReplacement = false;
        throw new Error("test_write_failed");
      }
      values.set(accountId, value);
    },
    async remove(accountId) {
      values.delete(accountId);
    },
  };
}

function conversationPanel(accountId: string) {
  return {
    kind: "private-conversation" as const,
    source: { type: "contact" as const, accountId },
    appearanceOverrides: {},
  };
}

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

function deferred<T>() {
  let resolve!: (value: T | PromiseLike<T>) => void;
  const promise = new Promise<T>((complete) => {
    resolve = complete;
  });
  return { promise, resolve };
}
