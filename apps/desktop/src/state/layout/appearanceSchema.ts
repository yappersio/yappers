import {
  isLocalLayoutId,
  UI_LAYOUT_MAX_BLUR,
  UI_LAYOUT_MAX_MANAGED_ASSETS,
  UI_LAYOUT_MAX_RADIUS,
} from "./limits";

export type AppearanceMaterial = "solid" | "soft-glass";
export type AppearanceFrameTint = "neutral" | "accent";
export type AppearanceBubbleSurface = "neutral" | "soft" | "accent";

export type AppearanceBackground =
  | { kind: "none" }
  | { kind: "safe-color"; token: "canvas" | "muted" | "accent" }
  | {
      kind: "managed-image";
      assetId: string;
      fit: "cover" | "contain";
      positionX: number;
      positionY: number;
      dim: number;
      blur: number;
      tint: "none" | "dark" | "light";
    };

export interface AppearanceConfig {
  material: AppearanceMaterial;
  background: AppearanceBackground;
  surfaceOpacity: number;
  frameStrength: number;
  frameTint: AppearanceFrameTint;
  panelRadius: number;
  incomingBubbleSurface: AppearanceBubbleSurface;
  outgoingBubbleSurface: AppearanceBubbleSurface;
  bubbleRadius: number;
}

export type AppearanceOverrides = Partial<AppearanceConfig>;

export type MessagesAppearanceTarget =
  | { scope: "defaults"; accountId: string }
  | { scope: "classic"; accountId: string }
  | { scope: "canvas"; accountId: string; canvasId: string }
  | {
      scope: "panel";
      accountId: string;
      canvasId: string;
      panelId: string;
    };

export function sameMessagesAppearanceTarget(
  current: MessagesAppearanceTarget,
  next: MessagesAppearanceTarget,
): boolean {
  if (
    current.scope !== next.scope ||
    current.accountId !== next.accountId
  ) {
    return false;
  }
  if (current.scope === "defaults" || current.scope === "classic") {
    return true;
  }
  if (
    next.scope === "defaults" ||
    next.scope === "classic" ||
    current.canvasId !== next.canvasId
  ) {
    return false;
  }
  return (
    current.scope === "canvas" ||
    (next.scope === "panel" && current.panelId === next.panelId)
  );
}

export function createDefaultAppearance(): AppearanceConfig {
  return {
    material: "solid",
    background: { kind: "none" },
    surfaceOpacity: 1,
    frameStrength: 0.35,
    frameTint: "neutral",
    panelRadius: 16,
    // Plain rows by default, as in Spaces and every concept (design-system
    // 10.9); bubbles only when the reader picks them.
    incomingBubbleSurface: "neutral",
    outgoingBubbleSurface: "neutral",
    bubbleRadius: 16,
  };
}

export function sameAppearanceLayer(
  left: AppearanceConfig | AppearanceOverrides | null,
  right: AppearanceConfig | AppearanceOverrides,
): boolean {
  if (left === null) return false;
  const keys = [
    "material",
    "background",
    "surfaceOpacity",
    "frameStrength",
    "frameTint",
    "panelRadius",
    "incomingBubbleSurface",
    "outgoingBubbleSurface",
    "bubbleRadius",
  ] as const;
  return keys.every((key) => {
    const leftHasKey = Object.hasOwn(left, key);
    const rightHasKey = Object.hasOwn(right, key);
    if (leftHasKey !== rightHasKey) return false;
    if (!leftHasKey) return true;
    return key === "background"
      ? sameBackground(left.background, right.background)
      : left[key] === right[key];
  });
}

export function parseAppearance(
  input: unknown,
  partial: false,
  managedAssets: Set<string>,
): AppearanceConfig | null;
export function parseAppearance(
  input: unknown,
  partial: true,
  managedAssets: Set<string>,
): AppearanceOverrides | null;
export function parseAppearance(
  input: unknown,
  partial: boolean,
  managedAssets: Set<string>,
): AppearanceConfig | AppearanceOverrides | null {
  const keys = [
    "material",
    "background",
    "surfaceOpacity",
    "frameStrength",
    "frameTint",
    "panelRadius",
    "incomingBubbleSurface",
    "outgoingBubbleSurface",
    "bubbleRadius",
  ] as const;
  if (!hasOnlyKeys(input, keys)) return null;
  if (!partial && keys.some((key) => input[key] === undefined)) return null;
  const result: AppearanceOverrides = {};
  if (input.material !== undefined) {
    if (input.material !== "solid" && input.material !== "soft-glass") return null;
    result.material = input.material;
  }
  if (input.background !== undefined) {
    const background = parseBackground(input.background, managedAssets);
    if (background === null) return null;
    result.background = background;
  }
  for (const [key, min, max] of [
    ["surfaceOpacity", 0, 1],
    ["frameStrength", 0, 1],
    ["panelRadius", 0, UI_LAYOUT_MAX_RADIUS],
    ["bubbleRadius", 0, UI_LAYOUT_MAX_RADIUS],
  ] as const) {
    const value = input[key];
    if (value !== undefined) {
      if (!isBoundedNumber(value, min, max)) return null;
      result[key] = value;
    }
  }
  if (input.frameTint !== undefined) {
    if (input.frameTint !== "neutral" && input.frameTint !== "accent") return null;
    result.frameTint = input.frameTint;
  }
  for (const key of ["incomingBubbleSurface", "outgoingBubbleSurface"] as const) {
    const value = input[key];
    if (value !== undefined) {
      if (value !== "neutral" && value !== "soft" && value !== "accent") {
        return null;
      }
      result[key] = value;
    }
  }
  return result;
}

function parseBackground(
  input: unknown,
  managedAssets: Set<string>,
): AppearanceBackground | null {
  if (!isRecord(input)) return null;
  if (hasOnlyKeys(input, ["kind"]) && input.kind === "none") {
    return { kind: "none" };
  }
  if (
    hasOnlyKeys(input, ["kind", "token"]) &&
    input.kind === "safe-color" &&
    (input.token === "canvas" ||
      input.token === "muted" ||
      input.token === "accent")
  ) {
    return { kind: "safe-color", token: input.token };
  }
  if (
    !hasOnlyKeys(input, [
      "kind",
      "assetId",
      "fit",
      "positionX",
      "positionY",
      "dim",
      "blur",
      "tint",
    ]) ||
    input.kind !== "managed-image" ||
    !isLocalLayoutId(input.assetId) ||
    (input.fit !== "cover" && input.fit !== "contain") ||
    !isBoundedNumber(input.positionX, 0, 1) ||
    !isBoundedNumber(input.positionY, 0, 1) ||
    !isBoundedNumber(input.dim, 0, 1) ||
    !isBoundedNumber(input.blur, 0, UI_LAYOUT_MAX_BLUR) ||
    (input.tint !== "none" && input.tint !== "dark" && input.tint !== "light")
  ) {
    return null;
  }
  managedAssets.add(input.assetId);
  if (managedAssets.size > UI_LAYOUT_MAX_MANAGED_ASSETS) return null;
  return {
    kind: "managed-image",
    assetId: input.assetId,
    fit: input.fit,
    positionX: input.positionX,
    positionY: input.positionY,
    dim: input.dim,
    blur: input.blur,
    tint: input.tint,
  };
}

function sameBackground(
  left: AppearanceBackground | undefined,
  right: AppearanceBackground | undefined,
): boolean {
  if (left === undefined || right === undefined) return left === right;
  if (left.kind !== right.kind) return false;
  if (left.kind === "none" || right.kind === "none") return true;
  if (left.kind === "safe-color" || right.kind === "safe-color") {
    return (
      left.kind === "safe-color" &&
      right.kind === "safe-color" &&
      left.token === right.token
    );
  }
  return (
    left.assetId === right.assetId &&
    left.fit === right.fit &&
    left.positionX === right.positionX &&
    left.positionY === right.positionY &&
    left.dim === right.dim &&
    left.blur === right.blur &&
    left.tint === right.tint
  );
}

function isBoundedNumber(
  input: unknown,
  minimum: number,
  maximum: number,
): input is number {
  return (
    typeof input === "number" &&
    Number.isFinite(input) &&
    input >= minimum &&
    input <= maximum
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
