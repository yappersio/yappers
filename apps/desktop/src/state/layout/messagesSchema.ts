import { createDefaultAppearance, parseAppearance, type AppearanceConfig } from "./appearanceSchema";
export type { AppearanceBackground, AppearanceConfig, AppearanceOverrides } from "./appearanceSchema";

export type MessagesDestination = { type: "classic" };
export interface MessagesLayout {
  defaults: { appearance: AppearanceConfig };
  lastDestination: MessagesDestination;
  classic: { lastAccountId: string | null; appearance: AppearanceConfig };
}
export function createDefaultMessagesLayout(): MessagesLayout {
  const appearance = createDefaultAppearance();
  return { defaults: { appearance }, lastDestination: { type: "classic" }, classic: { lastAccountId: null, appearance: { ...appearance, background: { kind: "none" } } } };
}
export function parseMessagesLayout(input: unknown, isStableId: (input: unknown) => input is string): MessagesLayout | null {
  // Retired fields are discarded, never interpreted or migrated into Workspaces.
  // Keep the unrelated inbox appearance and dock preferences in the same document.
  if (!hasOnlyKeys(input, ["defaults", "classic", "lastDestination", "canvasOrder", "canvases"])) return null;
  if (!hasOnlyKeys(input.defaults, ["appearance"]) || !hasOnlyKeys(input.classic, ["lastAccountId", "appearance"])) return null;
  const assets = new Set<string>();
  const defaults = parseAppearance(input.defaults.appearance, false, assets);
  const classic = parseAppearance(input.classic.appearance, false, assets);
  const lastAccountId = input.classic.lastAccountId;
  const destination = input.lastDestination;
  if (defaults === null || classic === null || (lastAccountId !== null && !isStableId(lastAccountId))) return null;
  if (!isRecord(destination) || (destination.type !== "classic" && destination.type !== "canvas")) return null;
  if (destination.type === "classic" && !hasOnlyKeys(destination, ["type"])) return null;
  return { defaults: { appearance: defaults }, lastDestination: { type: "classic" }, classic: { lastAccountId, appearance: classic } };
}
function hasOnlyKeys<const Key extends string>(input: unknown, keys: readonly Key[]): input is Record<Key, unknown> {
  return isRecord(input) && Object.keys(input).every(key => (keys as readonly string[]).includes(key));
}
function isRecord(input: unknown): input is Record<string, unknown> {
  return typeof input === "object" && input !== null && !Array.isArray(input);
}
