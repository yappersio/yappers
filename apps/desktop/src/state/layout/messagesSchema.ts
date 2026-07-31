import {
  createDefaultAppearance,
  parseAppearance,
  type AppearanceConfig,
  type AppearanceOverrides,
} from "./appearanceSchema";
import {
  countGraphemes,
  encodedByteLength,
  isLocalLayoutId,
  UI_LAYOUT_MAX_AXIS_CHILDREN,
  UI_LAYOUT_MAX_CANVASES,
  UI_LAYOUT_MAX_CANVAS_NAME_BYTES,
  UI_LAYOUT_MAX_CANVAS_NAME_GRAPHEMES,
  UI_LAYOUT_MAX_PANELS_PER_CANVAS,
  UI_LAYOUT_MAX_TREE_DEPTH,
  UI_LAYOUT_MAX_TREE_NODES,
  UI_LAYOUT_WEIGHT_TOLERANCE,
} from "./limits";

export { createDefaultAppearance } from "./appearanceSchema";
export type {
  AppearanceBackground,
  AppearanceConfig,
  AppearanceOverrides,
} from "./appearanceSchema";

export type MessagesDestination =
  | { type: "classic" }
  | { type: "canvas"; canvasId: string };

export type CanvasLayoutNode =
  | {
      type: "axis";
      axis: "row" | "column";
      weights: number[];
      children: CanvasLayoutNode[];
    }
  | { type: "panel"; instanceId: string };

export interface PrivateConversationPanel {
  kind: "private-conversation";
  source: {
    type: "contact";
    accountId: string;
  };
  appearanceOverrides: AppearanceOverrides;
}

export interface SpaceChannelPanel {
  kind: "space-channel";
  source: {
    spaceId: string;
    channelId: string;
  };
  appearanceOverrides: AppearanceOverrides;
}

export type CanvasPanelInstance =
  | PrivateConversationPanel
  | SpaceChannelPanel;

export interface CanvasRecord {
  name: string;
  focusedPanelId: string | null;
  appearance: AppearanceConfig;
  root: CanvasLayoutNode | null;
  panels: Record<string, CanvasPanelInstance>;
}

export interface MessagesLayout {
  defaults: {
    appearance: AppearanceConfig;
  };
  lastDestination: MessagesDestination;
  classic: {
    lastAccountId: string | null;
    appearance: AppearanceConfig;
  };
  canvasOrder: string[];
  canvases: Record<string, CanvasRecord>;
}

export function createDefaultMessagesLayout(): MessagesLayout {
  const appearance = createDefaultAppearance();
  return {
    defaults: { appearance },
    lastDestination: { type: "classic" },
    classic: {
      lastAccountId: null,
      appearance: { ...appearance, background: { kind: "none" } },
    },
    canvasOrder: [],
    canvases: {},
  };
}

export function parseMessagesLayout(
  input: unknown,
  isStableId: (input: unknown) => input is string,
): MessagesLayout | null {
  return parseMessagesLayoutVersion(input, isStableId, true);
}

export function parseMessagesLayoutV3(
  input: unknown,
  isStableId: (input: unknown) => input is string,
): MessagesLayout | null {
  return parseMessagesLayoutVersion(input, isStableId, false);
}

function parseMessagesLayoutVersion(
  input: unknown,
  isStableId: (input: unknown) => input is string,
  allowSpaceChannels: boolean,
): MessagesLayout | null {
  if (!hasOnlyKeys(input, ["defaults", "lastDestination", "classic", "canvasOrder", "canvases"])) {
    return null;
  }
  if (!hasOnlyKeys(input.defaults, ["appearance"])) return null;
  const managedAssets = new Set<string>();
  const defaultsAppearance = parseAppearance(
    input.defaults.appearance,
    false,
    managedAssets,
  );
  const lastDestination = parseDestination(input.lastDestination);
  if (!hasOnlyKeys(input.classic, ["lastAccountId", "appearance"])) return null;
  const classicAccountId =
    input.classic.lastAccountId === null && input.classic.lastAccountId !== undefined
      ? null
      : isStableId(input.classic.lastAccountId)
        ? input.classic.lastAccountId
        : undefined;
  const classicAppearance = parseAppearance(
    input.classic.appearance,
    false,
    managedAssets,
  );
  if (
    defaultsAppearance === null ||
    lastDestination === null ||
    classicAccountId === undefined ||
    classicAppearance === null ||
    !Array.isArray(input.canvasOrder) ||
    !isRecord(input.canvases)
  ) {
    return null;
  }

  const canvasEntries = Object.entries(input.canvases);
  if (
    canvasEntries.length > UI_LAYOUT_MAX_CANVASES ||
    input.canvasOrder.length !== canvasEntries.length
  ) {
    return null;
  }
  const canvasIds = new Set<string>();
  for (const canvasId of input.canvasOrder) {
    if (
      !isLocalLayoutId(canvasId) ||
      canvasIds.has(canvasId) ||
      input.canvases[canvasId] === undefined
    ) {
      return null;
    }
    canvasIds.add(canvasId);
  }
  if (canvasEntries.some(([canvasId]) => !canvasIds.has(canvasId))) return null;

  const canvases: Record<string, CanvasRecord> = {};
  for (const canvasId of input.canvasOrder) {
    const parsed = parseCanvas(
      input.canvases[canvasId],
      isStableId,
      managedAssets,
      allowSpaceChannels,
    );
    if (parsed === null) return null;
    canvases[canvasId] = parsed;
  }
  if (
    lastDestination.type === "canvas" &&
    canvases[lastDestination.canvasId] === undefined
  ) {
    return null;
  }
  return {
    defaults: { appearance: defaultsAppearance },
    lastDestination,
    classic: {
      lastAccountId: classicAccountId,
      appearance: classicAppearance,
    },
    canvasOrder: [...input.canvasOrder],
    canvases,
  };
}

function parseCanvas(
  input: unknown,
  isStableId: (input: unknown) => input is string,
  managedAssets: Set<string>,
  allowSpaceChannels: boolean,
): CanvasRecord | null {
  if (!hasOnlyKeys(input, ["name", "focusedPanelId", "appearance", "root", "panels"])) {
    return null;
  }
  if (
    !isValidCanvasName(input.name) ||
    !isRecord(input.panels) ||
    Object.keys(input.panels).length > UI_LAYOUT_MAX_PANELS_PER_CANVAS
  ) {
    return null;
  }
  const appearance = parseAppearance(input.appearance, false, managedAssets);
  if (appearance === null) return null;

  const panels: Record<string, CanvasPanelInstance> = {};
  const sources = new Set<string>();
  for (const [instanceId, value] of Object.entries(input.panels)) {
    if (!isLocalLayoutId(instanceId)) return null;
    const panel = parsePanel(
      value,
      isStableId,
      managedAssets,
      allowSpaceChannels,
    );
    const sourceKey = panel === null ? null : panelSourceKey(panel);
    if (panel === null || sourceKey === null || sources.has(sourceKey)) return null;
    sources.add(sourceKey);
    panels[instanceId] = panel;
  }

  const referenced = new Set<string>();
  const budget = { nodes: 0 };
  const root =
    input.root === null
      ? null
      : parseLayoutNode(input.root, 1, budget, referenced, panels);
  if (input.root !== null && root === null) return null;
  if (
    referenced.size !== Object.keys(panels).length ||
    Object.keys(panels).some((instanceId) => !referenced.has(instanceId))
  ) {
    return null;
  }
  const focusedPanelId =
    input.focusedPanelId === null
      ? null
      : isLocalLayoutId(input.focusedPanelId) &&
          panels[input.focusedPanelId] !== undefined
        ? input.focusedPanelId
        : undefined;
  if (focusedPanelId === undefined) return null;
  return {
    name: input.name,
    focusedPanelId,
    appearance,
    root,
    panels,
  };
}

function parsePanel(
  input: unknown,
  isStableId: (input: unknown) => input is string,
  managedAssets: Set<string>,
  allowSpaceChannels: boolean,
): CanvasPanelInstance | null {
  if (!hasOnlyKeys(input, ["kind", "source", "appearanceOverrides"])) {
    return null;
  }
  const appearanceOverrides = parseAppearance(
    input.appearanceOverrides,
    true,
    managedAssets,
  );
  if (appearanceOverrides === null) return null;
  if (
    input.kind === "private-conversation" &&
    hasOnlyKeys(input.source, ["type", "accountId"]) &&
    input.source.type === "contact" &&
    isStableId(input.source.accountId)
  ) {
    return {
        kind: "private-conversation",
        source: { type: "contact", accountId: input.source.accountId },
        appearanceOverrides,
      };
  }
  if (
    allowSpaceChannels &&
    input.kind === "space-channel" &&
    hasOnlyKeys(input.source, ["spaceId", "channelId"]) &&
    isStableId(input.source.spaceId) &&
    isStableId(input.source.channelId)
  ) {
    return {
      kind: "space-channel",
      source: {
        spaceId: input.source.spaceId,
        channelId: input.source.channelId,
      },
      appearanceOverrides,
    };
  }
  return null;
}

export function panelSourceKey(panel: CanvasPanelInstance): string {
  switch (panel.kind) {
    case "private-conversation":
      return JSON.stringify(["private-conversation", panel.source.accountId]);
    case "space-channel":
      return spaceChannelSourceKey(
        panel.source.spaceId,
        panel.source.channelId,
      );
  }
}

export function spaceChannelSourceKey(
  spaceId: string,
  channelId: string,
): string {
  return JSON.stringify(["space-channel", spaceId, channelId]);
}

function parseLayoutNode(
  input: unknown,
  depth: number,
  budget: { nodes: number },
  referenced: Set<string>,
  panels: Readonly<Record<string, CanvasPanelInstance>>,
): CanvasLayoutNode | null {
  budget.nodes += 1;
  if (depth > UI_LAYOUT_MAX_TREE_DEPTH || budget.nodes > UI_LAYOUT_MAX_TREE_NODES) {
    return null;
  }
  if (hasOnlyKeys(input, ["type", "instanceId"]) && input.type === "panel") {
    if (
      !isLocalLayoutId(input.instanceId) ||
      panels[input.instanceId] === undefined ||
      referenced.has(input.instanceId)
    ) {
      return null;
    }
    referenced.add(input.instanceId);
    return { type: "panel", instanceId: input.instanceId };
  }
  if (
    !hasOnlyKeys(input, ["type", "axis", "weights", "children"]) ||
    input.type !== "axis" ||
    (input.axis !== "row" && input.axis !== "column") ||
    !Array.isArray(input.weights) ||
    !Array.isArray(input.children) ||
    input.children.length < 2 ||
    input.children.length > UI_LAYOUT_MAX_AXIS_CHILDREN ||
    input.weights.length !== input.children.length
  ) {
    return null;
  }
  const weights = parseWeights(input.weights);
  if (weights === null) return null;
  const children: CanvasLayoutNode[] = [];
  for (const child of input.children) {
    const parsed = parseLayoutNode(
      child,
      depth + 1,
      budget,
      referenced,
      panels,
    );
    if (parsed === null) return null;
    children.push(parsed);
  }
  return { type: "axis", axis: input.axis, weights, children };
}

function parseWeights(input: unknown[]): number[] | null {
  if (
    input.some(
      (weight) =>
        typeof weight !== "number" || !Number.isFinite(weight) || weight <= 0,
    )
  ) {
    return null;
  }
  const sum = (input as number[]).reduce((total, weight) => total + weight, 0);
  if (Math.abs(sum - 1) > UI_LAYOUT_WEIGHT_TOLERANCE) return null;
  return (input as number[]).map((weight) => weight / sum);
}

function parseDestination(input: unknown): MessagesDestination | null {
  if (!isRecord(input)) return null;
  if (hasOnlyKeys(input, ["type"]) && input.type === "classic") {
    return { type: "classic" };
  }
  if (
    hasOnlyKeys(input, ["type", "canvasId"]) &&
    input.type === "canvas" &&
    isLocalLayoutId(input.canvasId)
  ) {
    return { type: "canvas", canvasId: input.canvasId };
  }
  return null;
}

export function isValidCanvasName(input: unknown): input is string {
  return (
    typeof input === "string" &&
    input.trim().length > 0 &&
    countGraphemes(input) <= UI_LAYOUT_MAX_CANVAS_NAME_GRAPHEMES &&
    encodedByteLength(input) <= UI_LAYOUT_MAX_CANVAS_NAME_BYTES &&
    !/[\u0000-\u001f\u007f]/u.test(input)
  );
}

function hasOnlyKeys<const Key extends string>(
  input: unknown,
  keys: readonly Key[],
): input is Record<Key, unknown> {
  return (
    isRecord(input) &&
    Object.keys(input).every((key) => (keys as readonly string[]).includes(key))
  );
}

function isRecord(input: unknown): input is Record<string, unknown> {
  return typeof input === "object" && input !== null && !Array.isArray(input);
}
