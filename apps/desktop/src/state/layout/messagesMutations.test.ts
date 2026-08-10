import { describe, expect, it } from "vitest";

import { createDefaultUiLayout } from "./schema";
import {
  commitMessagesAppearance,
  createMessagesCanvas,
  commitMessagesCanvas,
  deleteMessagesCanvas,
  destinationAfterCanvasDelete,
  moveMessagesCanvas,
  rememberClassicAccount,
  renameMessagesCanvas,
  selectMessagesDestination,
} from "./messagesMutations";

describe("Messages layout mutations", () => {
  it("creates a blank Canvas with a stable id and one revision", () => {
    const initial = createDefaultUiLayout("account-a");
    const created = createMessagesCanvas(initial, "canvas-abc-123", " Work ");
    expect(created).not.toBe(initial);
    expect(created.layoutRevision).toBe(1);
    expect(created.messages.canvasOrder).toEqual(["canvas-abc-123"]);
    expect(created.messages.canvases["canvas-abc-123"]).toMatchObject({
      name: "Work",
      root: null,
      focusedPanelId: null,
      panels: {},
    });
    expect(createMessagesCanvas(created, "canvas-abc-123", "Again")).toBe(
      created,
    );
    expect(createMessagesCanvas(initial, "../canvas", "Work")).toBe(initial);
  });

  it("validates rename and persists only completed semantic changes", () => {
    const created = createMessagesCanvas(
      createDefaultUiLayout("account-a"),
      "canvas-a",
      "Alpha",
    );
    expect(renameMessagesCanvas(created, "canvas-a", " Beta ")).toMatchObject({
      layoutRevision: 2,
      messages: { canvases: { "canvas-a": { name: "Beta" } } },
    });
    expect(renameMessagesCanvas(created, "canvas-a", "   ")).toBe(created);
    expect(renameMessagesCanvas(created, "missing", "Beta")).toBe(created);
  });

  it("reorders deterministically and ignores boundary moves", () => {
    let document = createDefaultUiLayout("account-a");
    for (const id of ["canvas-a", "canvas-b", "canvas-c"]) {
      document = createMessagesCanvas(document, id, id);
    }
    const moved = moveMessagesCanvas(document, "canvas-b", "forward");
    expect(moved.messages.canvasOrder).toEqual([
      "canvas-a",
      "canvas-c",
      "canvas-b",
    ]);
    expect(moveMessagesCanvas(moved, "canvas-a", "backward")).toBe(moved);
  });

  it("chooses next, previous, then Classic after Canvas deletion", () => {
    let document = createDefaultUiLayout("account-a");
    for (const id of ["canvas-a", "canvas-b", "canvas-c"]) {
      document = createMessagesCanvas(document, id, id);
    }
    expect(destinationAfterCanvasDelete(document, "canvas-b")).toEqual({
      type: "canvas",
      canvasId: "canvas-c",
    });
    expect(destinationAfterCanvasDelete(document, "canvas-c")).toEqual({
      type: "canvas",
      canvasId: "canvas-b",
    });
    document = selectMessagesDestination(document, {
      type: "canvas",
      canvasId: "canvas-b",
    });
    const deleted = deleteMessagesCanvas(document, "canvas-b");
    expect(deleted.messages.canvasOrder).toEqual(["canvas-a", "canvas-c"]);
    expect(deleted.messages.lastDestination).toEqual({
      type: "canvas",
      canvasId: "canvas-c",
    });
    const finalCanvas = deleteMessagesCanvas(
      deleteMessagesCanvas(deleted, "canvas-a"),
      "canvas-c",
    );
    expect(finalCanvas.messages.lastDestination).toEqual({ type: "classic" });
  });

  it("stores only valid destination and Classic account preferences", () => {
    const initial = createDefaultUiLayout("account-a");
    expect(
      selectMessagesDestination(initial, {
        type: "canvas",
        canvasId: "missing",
      }),
    ).toBe(initial);
    const remembered = rememberClassicAccount(initial, "peer-a");
    expect(remembered.messages.classic.lastAccountId).toBe("peer-a");
    expect(rememberClassicAccount(remembered, "../peer")).toBe(remembered);
  });

  it("refuses unrevisioned mutation at the safe integer boundary", () => {
    const document = createDefaultUiLayout("account-a");
    document.layoutRevision = Number.MAX_SAFE_INTEGER;
    expect(createMessagesCanvas(document, "canvas-a", "Alpha")).toBe(document);
  });

  it("commits only schema-valid engine output", () => {
    const created = createMessagesCanvas(
      createDefaultUiLayout("account-a"),
      "canvas-a",
      "Alpha",
    );
    const canvas = created.messages.canvases["canvas-a"];
    const committed = commitMessagesCanvas(created, "canvas-a", canvas, {
      ...canvas,
      focusedPanelId: "panel-a",
      root: { type: "panel", instanceId: "panel-a" },
      panels: {
        "panel-a": {
          kind: "private-conversation",
          source: { type: "contact", accountId: "peer-a" },
          appearanceOverrides: {},
        },
      },
    });
    expect(committed.layoutRevision).toBe(created.layoutRevision + 1);
    expect(
      commitMessagesCanvas(created, "canvas-a", canvas, {
        ...canvas,
        focusedPanelId: "missing",
      }),
    ).toBe(created);
    const renamed = renameMessagesCanvas(created, "canvas-a", "Renamed");
    expect(
      commitMessagesCanvas(renamed, "canvas-a", canvas, {
        ...canvas,
        focusedPanelId: null,
      }),
    ).toBe(renamed);
  });

  it("commits bounded appearance layers and resets panel inheritance", () => {
    let document = createMessagesCanvas(
      createDefaultUiLayout("account-a"),
      "canvas-a",
      "Alpha",
    );
    const blankCanvas = document.messages.canvases["canvas-a"];
    document = commitMessagesCanvas(document, "canvas-a", blankCanvas, {
      ...blankCanvas,
      focusedPanelId: "panel-a",
      root: { type: "panel", instanceId: "panel-a" },
      panels: {
        "panel-a": {
          kind: "private-conversation",
          source: { type: "contact", accountId: "peer-a" },
          appearanceOverrides: {},
        },
      },
    });
    const canvasTarget = {
      scope: "canvas" as const,
      accountId: "account-a",
      canvasId: "canvas-a",
    };
    const canvasAppearance = {
      ...document.messages.canvases["canvas-a"].appearance,
      material: "soft-glass" as const,
    };
    document = commitMessagesAppearance(
      document,
      canvasTarget,
      canvasAppearance,
    );
    const panelTarget = {
      scope: "panel" as const,
      accountId: "account-a",
      canvasId: "canvas-a",
      panelId: "panel-a",
    };
    const overridden = commitMessagesAppearance(document, panelTarget, {
      panelRadius: 8,
    });
    expect(
      overridden.messages.canvases["canvas-a"].panels["panel-a"]
        .appearanceOverrides,
    ).toEqual({ panelRadius: 8 });
    const reset = commitMessagesAppearance(overridden, panelTarget, {});
    expect(
      reset.messages.canvases["canvas-a"].panels["panel-a"]
        .appearanceOverrides,
    ).toEqual({});
    expect(
      commitMessagesAppearance(reset, panelTarget, {
        panelRadius: 10_000,
      }),
    ).toBe(reset);
    expect(
      commitMessagesAppearance(
        reset,
        { ...canvasTarget, accountId: "account-b" },
        canvasAppearance,
      ),
    ).toBe(reset);
  });
});
