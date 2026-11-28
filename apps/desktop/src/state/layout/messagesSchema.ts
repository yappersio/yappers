import { UI_LAYOUT_MAX_CANVAS_CHATS } from "./limits";
import { createDefaultAppearance, parseAppearance, type AppearanceConfig } from "./appearanceSchema";
export type { AppearanceBackground, AppearanceConfig, AppearanceOverrides } from "./appearanceSchema";

export type MessagesDestination = { type: "classic" };
export interface MessagesLayout {
  defaults: { appearance: AppearanceConfig };
  lastDestination: MessagesDestination;
  classic: { lastAccountId: string | null };
  /** The chat appearance of each conversation in the Workspace windows (the Canvas), by conversation key. */
  canvas: { chats: Record<string, AppearanceConfig> };
}
export function createDefaultMessagesLayout(): MessagesLayout {
  const appearance = createDefaultAppearance();
  return { defaults: { appearance }, lastDestination: { type: "classic" }, classic: { lastAccountId: null }, canvas: { chats: {} } };
}
export function parseMessagesLayout(input: unknown, isStableId: (input: unknown) => input is string): MessagesLayout | null {
  if (!hasOnlyKeys(input, ["defaults", "classic", "canvas", "lastDestination"])) return null;
  if (!hasOnlyKeys(input.defaults, ["appearance"]) || !hasOnlyKeys(input.classic, ["lastAccountId"]) || !hasOnlyKeys(input.canvas, ["chats"])) return null;
  const assets = new Set<string>();
  const defaults = parseAppearance(input.defaults.appearance, false, assets);
  const chats = parseCanvasChats(input.canvas.chats, isStableId, assets);
  const lastAccountId = input.classic.lastAccountId;
  const destination = input.lastDestination;
  if (defaults === null || chats === null || (lastAccountId !== null && !isStableId(lastAccountId))) return null;
  if (!hasOnlyKeys(destination, ["type"]) || destination.type !== "classic") return null;
  return { defaults: { appearance: defaults }, lastDestination: { type: "classic" }, classic: { lastAccountId }, canvas: { chats } };
}
function parseCanvasChats(
  input: unknown,
  isStableId: (input: unknown) => input is string,
  assets: Set<string>,
): Record<string, AppearanceConfig> | null {
  if (!isRecord(input)) return null;
  const entries = Object.entries(input);
  if (entries.length > UI_LAYOUT_MAX_CANVAS_CHATS) return null;
  const chats: Record<string, AppearanceConfig> = {};
  for (const [chatId, value] of entries) {
    if (!isStableId(chatId)) return null;
    const parsed = parseAppearance(value, false, assets);
    if (parsed === null) return null;
    chats[chatId] = parsed;
  }
  return chats;
}
function hasOnlyKeys<const Key extends string>(input: unknown, keys: readonly Key[]): input is Record<Key, unknown> {
  return isRecord(input) && Object.keys(input).every(key => (keys as readonly string[]).includes(key));
}
function isRecord(input: unknown): input is Record<string, unknown> {
  return typeof input === "object" && input !== null && !Array.isArray(input);
}
