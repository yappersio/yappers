import { describe, expect, it } from "vitest";

import {
  UI_LAYOUT_MAX_BYTES,
  UI_LAYOUT_MAX_CANVASES,
  UI_LAYOUT_MAX_PANELS_PER_CANVAS,
} from "./limits";
import {
  createDefaultAppearance,
  createDefaultMessagesLayout,
  type AppearanceConfig,
  type CanvasLayoutNode,
  type CanvasPanelInstance,
  type CanvasRecord,
} from "./messagesSchema";
import {
  createDefaultUiLayout,
  parseUiLayoutDocument,
  type UiLayoutDocument,
} from "./schema";

describe("Messages layout schema v4", () => {
  it("defaults to Classic with no implicit Canvas", () => {
    expect(createDefaultMessagesLayout()).toMatchObject({
      lastDestination: { type: "classic" },
      classic: { lastAccountId: null },
      canvasOrder: [],
      canvases: {},
    });
  });

  it("accepts a bounded Canvas and normalizes near-unit weights", () => {
    const document = createDefaultUiLayout("account-a");
    document.messages = messagesWithCanvas(
      canvasWithPanels([
        panel("panel-a", "peer-a"),
        panel("panel-b", "peer-b"),
      ]),
    );
    const axis = document.messages.canvases["canvas-a"].root;
    if (axis?.type !== "axis") throw new Error("fixture axis missing");
    axis.weights = [0.4999999, 0.5000001];
    expect(parseUiLayoutDocument(document, "account-a")).toEqual(document);
  });

  it.each([
    ["invalid local id", (document: UiLayoutDocument) => {
      document.messages.canvasOrder = ["../canvas"];
      document.messages.canvases["../canvas"] =
        document.messages.canvases["canvas-a"];
      delete document.messages.canvases["canvas-a"];
    }],
    ["control character in name", (document: UiLayoutDocument) => {
      document.messages.canvases["canvas-a"].name = "Work\u0000";
    }],
    ["non-positive weight", (document: UiLayoutDocument) => {
      const root = document.messages.canvases["canvas-a"].root;
      if (root?.type === "axis") root.weights = [1, 0];
    }],
    ["non-normalized weight", (document: UiLayoutDocument) => {
      const root = document.messages.canvases["canvas-a"].root;
      if (root?.type === "axis") root.weights = [0.8, 0.8];
    }],
    ["duplicate conversation", (document: UiLayoutDocument) => {
      const panel = document.messages.canvases["canvas-a"].panels["panel-b"];
      if (panel.kind === "private-conversation") panel.source.accountId = "peer-a";
    }],
    ["unreferenced panel", (document: UiLayoutDocument) => {
      document.messages.canvases["canvas-a"].panels["panel-c"] =
        panelInstance("peer-c");
    }],
    ["canonical profile copy", (document: UiLayoutDocument) => {
      Object.assign(
        document.messages.canvases["canvas-a"].panels["panel-a"],
        { profile: { displayName: "Secret copy" } },
      );
    }],
    ["message body copy", (document: UiLayoutDocument) => {
      Object.assign(document.messages.canvases["canvas-a"], {
        messageBody: "must not persist",
      });
    }],
    ["raw background path", (document: UiLayoutDocument) => {
      document.messages.canvases["canvas-a"].appearance.background = {
        kind: "managed-image",
        assetId: "asset-a",
        fit: "cover",
        positionX: 0.5,
        positionY: 0.5,
        dim: 0.5,
        blur: 0,
        tint: "none",
        path: "C:\\private",
      } as AppearanceConfig["background"];
    }],
  ])("rejects %s", (_label, mutate) => {
    const document = createDefaultUiLayout("account-a");
    document.messages = messagesWithCanvas(
      canvasWithPanels([
        panel("panel-a", "peer-a"),
        panel("panel-b", "peer-b"),
      ]),
    );
    mutate(document);
    expect(parseUiLayoutDocument(document, "account-a")).toBeNull();
  });

  it("rejects hostile depth without recursing beyond the bound", () => {
    const document = createDefaultUiLayout("account-a");
    const panels: Record<string, CanvasPanelInstance> = {};
    let root: CanvasLayoutNode = { type: "panel", instanceId: "panel-0" };
    panels["panel-0"] = panelInstance("peer-0");
    for (let depth = 1; depth <= 8; depth += 1) {
      const siblingId = `panel-${depth}`;
      panels[siblingId] = panelInstance(`peer-${depth}`);
      root = {
        type: "axis",
        axis: depth % 2 === 0 ? "row" : "column",
        weights: [0.5, 0.5],
        children: [root, { type: "panel", instanceId: siblingId }],
      };
    }
    document.messages = messagesWithCanvas({
      name: "Too deep",
      focusedPanelId: "panel-0",
      appearance: createDefaultAppearance(),
      root,
      panels,
    });
    expect(parseUiLayoutDocument(document, "account-a")).toBeNull();
  });

  it("accepts one exact Space channel source and rejects duplicates", () => {
    const document = createDefaultUiLayout("account-a");
    const channel: CanvasPanelInstance = {
      kind: "space-channel",
      source: { spaceId: "space-a", channelId: "general" },
      appearanceOverrides: {},
    };
    document.messages = messagesWithCanvas(
      canvasWithPanels([
        panel("panel-a", "peer-a"),
        { instanceId: "panel-space", instance: channel },
      ]),
    );
    expect(parseUiLayoutDocument(document, "account-a")).toEqual(document);
    document.messages.canvases["canvas-a"].panels["panel-space-copy"] = channel;
    const root = document.messages.canvases["canvas-a"].root;
    if (root?.type !== "axis") throw new Error("fixture axis missing");
    root.children.push({ type: "panel", instanceId: "panel-space-copy" });
    root.weights = root.children.map(() => 1 / root.children.length);
    expect(parseUiLayoutDocument(document, "account-a")).toBeNull();
  });

  it("rejects Canvas and panel counts above their central bounds", () => {
    const canvasOverflow = createDefaultUiLayout("account-a");
    for (let index = 0; index <= UI_LAYOUT_MAX_CANVASES; index += 1) {
      const canvasId = `canvas-${index}`;
      canvasOverflow.messages.canvasOrder.push(canvasId);
      canvasOverflow.messages.canvases[canvasId] = emptyCanvas();
    }
    expect(parseUiLayoutDocument(canvasOverflow, "account-a")).toBeNull();

    const panelOverflow = createDefaultUiLayout("account-a");
    const panels = Array.from(
      { length: UI_LAYOUT_MAX_PANELS_PER_CANVAS + 1 },
      (_, index) => panel(`panel-${index}`, `peer-${index}`),
    );
    panelOverflow.messages = messagesWithCanvas(canvasWithPanels(panels));
    expect(parseUiLayoutDocument(panelOverflow, "account-a")).toBeNull();
  });

  it("keeps the measured maximum Messages fixture within the byte budget", () => {
    const document = maximumMessagesFixture();
    const serialized = JSON.stringify(document);
    const bytes = new TextEncoder().encode(serialized).byteLength;
    expect(bytes).toBeGreaterThan(128 * 1024);
    expect(bytes).toBeLessThanOrEqual(UI_LAYOUT_MAX_BYTES);
    expect(parseUiLayoutDocument(document, document.accountId)).not.toBeNull();
  });
});

function messagesWithCanvas(canvas: CanvasRecord) {
  const messages = createDefaultMessagesLayout();
  messages.lastDestination = { type: "canvas", canvasId: "canvas-a" };
  messages.canvasOrder = ["canvas-a"];
  messages.canvases["canvas-a"] = canvas;
  return messages;
}

function emptyCanvas(): CanvasRecord {
  return {
    name: "Blank",
    focusedPanelId: null,
    appearance: createDefaultAppearance(),
    root: null,
    panels: {},
  };
}

function panel(instanceId: string, accountId: string) {
  return { instanceId, instance: panelInstance(accountId) };
}

function panelInstance(accountId: string): CanvasPanelInstance {
  return {
    kind: "private-conversation",
    source: { type: "contact", accountId },
    appearanceOverrides: {},
  };
}

function canvasWithPanels(
  entries: { instanceId: string; instance: CanvasPanelInstance }[],
): CanvasRecord {
  const panels = Object.fromEntries(
    entries.map(({ instanceId, instance }) => [instanceId, instance]),
  );
  const children = entries.map(
    ({ instanceId }) =>
      ({ type: "panel", instanceId }) satisfies CanvasLayoutNode,
  );
  return {
    name: "Work",
    focusedPanelId: entries[0]?.instanceId ?? null,
    appearance: createDefaultAppearance(),
    root:
      children.length === 0
        ? null
        : children.length === 1
          ? children[0]
          : {
              type: "axis",
              axis: "row",
              weights: children.map(() => 1 / children.length),
              children,
            },
    panels,
  };
}

function maximumMessagesFixture(): UiLayoutDocument {
  const document = createDefaultUiLayout("a".repeat(256));
  const appearance: AppearanceConfig = {
    ...createDefaultAppearance(),
    material: "soft-glass",
    background: {
      kind: "managed-image",
      assetId: `asset-${"a".repeat(90)}`,
      fit: "contain",
      positionX: 1,
      positionY: 1,
      dim: 1,
      blur: 32,
      tint: "light",
    },
    surfaceOpacity: 0,
    frameStrength: 1,
    frameTint: "accent",
    panelRadius: 32,
    incomingBubbleSurface: "soft",
    outgoingBubbleSurface: "accent",
    bubbleRadius: 32,
  };
  document.layoutRevision = Number.MAX_SAFE_INTEGER;
  document.messages.defaults.appearance = appearance;
  document.messages.classic = {
    lastAccountId: "f".repeat(256),
    appearance,
  };
  for (let canvasIndex = 0; canvasIndex < UI_LAYOUT_MAX_CANVASES; canvasIndex += 1) {
    const canvasId = `canvas-${canvasIndex}-${"x".repeat(75)}`;
    const entries = Array.from(
      { length: UI_LAYOUT_MAX_PANELS_PER_CANVAS },
      (_, panelIndex) => {
        const instanceId = `panel-${canvasIndex}-${panelIndex}-${"x".repeat(70)}`;
        return {
          instanceId,
          instance: {
            ...panelInstance(
              `${"f".repeat(252)}${panelIndex.toString().padStart(4, "0")}`,
            ),
            appearanceOverrides: appearance,
          },
        };
      },
    );
    const canvas = canvasWithPanels(entries);
    const panelNodes = entries.map(
      ({ instanceId }) =>
        ({ type: "panel", instanceId }) satisfies CanvasLayoutNode,
    );
    canvas.name = "\u{1f600}".repeat(48);
    canvas.appearance = appearance;
    canvas.focusedPanelId = entries.at(-1)!.instanceId;
    canvas.root = {
      type: "axis",
      axis: "row",
      weights: [0.5, 0.5],
      children: [
        {
          type: "axis",
          axis: "column",
          weights: Array(8).fill(1 / 8),
          children: panelNodes.slice(0, 8),
        },
        {
          type: "axis",
          axis: "column",
          weights: Array(8).fill(1 / 8),
          children: panelNodes.slice(8),
        },
      ],
    };
    document.messages.canvasOrder.push(canvasId);
    document.messages.canvases[canvasId] = canvas;
  }
  document.messages.lastDestination = {
    type: "canvas",
    canvasId: document.messages.canvasOrder.at(-1)!,
  };
  return document;
}
