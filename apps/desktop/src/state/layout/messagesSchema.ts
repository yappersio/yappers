import { createDefaultAppearance, parseAppearance, type AppearanceConfig } from "./appearanceSchema";
export type { AppearanceBackground, AppearanceConfig, AppearanceOverrides } from "./appearanceSchema";

export type MessagesDestination = { type: "classic" };
export interface MessagesLayout {
  defaults: { appearance: AppearanceConfig };
  lastDestination: MessagesDestination;
  classic: { lastAccountId: string | null };
  /** The chat appearance of the Workspace windows (the Canvas). */
  canvas: { appearance: AppearanceConfig };
}
export function createDefaultMessagesLayout(): MessagesLayout {
  const appearance = createDefaultAppearance();
  return { defaults: { appearance }, lastDestination: { type: "classic" }, classic: { lastAccountId: null }, canvas: { appearance: { ...appearance } } };
}
export function parseMessagesLayout(input: unknown, isStableId: (input: unknown) => input is string): MessagesLayout | null {
  if (!hasOnlyKeys(input, ["defaults", "classic", "canvas", "lastDestination"])) return null;
  if (!hasOnlyKeys(input.defaults, ["appearance"]) || !hasOnlyKeys(input.classic, ["lastAccountId"]) || !hasOnlyKeys(input.canvas, ["appearance"])) return null;
  const assets = new Set<string>();
  const defaults = parseAppearance(input.defaults.appearance, false, assets);
  const canvas = parseAppearance(input.canvas.appearance, false, assets);
  const lastAccountId = input.classic.lastAccountId;
  const destination = input.lastDestination;
  if (defaults === null || canvas === null || (lastAccountId !== null && !isStableId(lastAccountId))) return null;
  if (!hasOnlyKeys(destination, ["type"]) || destination.type !== "classic") return null;
  return { defaults: { appearance: defaults }, lastDestination: { type: "classic" }, classic: { lastAccountId }, canvas: { appearance: canvas } };
}
function hasOnlyKeys<const Key extends string>(input: unknown, keys: readonly Key[]): input is Record<Key, unknown> {
  return isRecord(input) && Object.keys(input).every(key => (keys as readonly string[]).includes(key));
}
function isRecord(input: unknown): input is Record<string, unknown> {
  return typeof input === "object" && input !== null && !Array.isArray(input);
}
