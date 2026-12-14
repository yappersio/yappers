import {
  DEFAULT_WORKSPACES, MAX_WORKSPACES, MAX_WORKSPACE_TEMPLATES, MAX_WORKSPACE_WINDOWS, sourceKey,
  type ConversationSource, type Workspace, type WorkspaceArrangement, type WorkspaceDocument,
  type WorkspaceNode, type WorkspaceRect, type WorkspaceSource,
} from "../model/types";
import { enCatalog } from "../../../i18n/catalogs/en";
import { loadedCatalog } from "../../../i18n/catalogs/loadCatalog";
import type { Locale } from "../../../i18n/types";
import { workspaceInvariant } from "../model/tree";

export const WORKSPACE_STORAGE_PREFIX = "hub.workspaces.v1.";
export const WORKSPACE_MAX_BYTES = 256 * 1024;
const record = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);
const id = (value: unknown): value is string => typeof value === "string" && value.length > 0 && value.length <= 256
  && !/[\u0000-\u001f]/u.test(value) && !["__proto__", "prototype", "constructor"].includes(value);
export const validWorkspaceName = (value: unknown): value is string => typeof value === "string" && value.trim().length > 0 && Array.from(value).length <= 80;
const finite = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value);

export function workspaceStorageKey(accountId: string): string { return WORKSPACE_STORAGE_PREFIX + encodeURIComponent(accountId); }
export function createWorkspace(workspaceId: string, name: string): Workspace {
  return { id: workspaceId, name, root: null, windows: {}, floating: {}, focusedId: null, mode: "dwindle", gaps: true };
}
export function createWorkspaceDocument(locale: Locale = "en"): WorkspaceDocument {
  const order = Array.from({ length: DEFAULT_WORKSPACES }, (_, n) => `workspace-${n + 1}`);
  const defaultName = (loadedCatalog(locale) ?? enCatalog).workspaces.defaultName;
  return { version: 1, activeWorkspaceId: order[0], order, workspaces: Object.fromEntries(order.map((key, n) =>
    [key, createWorkspace(key, defaultName(n + 1))])), templates: [] };
}
export function parseSource(input: unknown): WorkspaceSource | null {
  if (!record(input)) return null;
  if (input.kind === "dm" && id(input.peerId)) return { kind: "dm", peerId: input.peerId };
  if (input.kind === "group" && id(input.groupId) && id(input.channelId)) return { kind: "group", groupId: input.groupId, channelId: input.channelId };
  if (["channel", "voice", "stage"].includes(String(input.kind)) && id(input.spaceId) && id(input.channelId)) {
    return { kind: input.kind as "channel" | "voice" | "stage", spaceId: input.spaceId, channelId: input.channelId };
  }
  if (input.kind === "share" && id(input.spaceId) && id(input.channelId) && (input.streamId === undefined || id(input.streamId))) {
    return { kind: "share", spaceId: input.spaceId, channelId: input.channelId, ...(input.streamId === undefined ? {} : { streamId: input.streamId }) };
  }
  if (input.kind === "space" && id(input.spaceId)) {
    if (input.room === undefined) return { kind: "space", spaceId: input.spaceId };
    const room = input.room;
    if (!record(room) || (room.kind !== "channel" && room.kind !== "voice") || !id(room.channelId)) return null;
    return { kind: "space", spaceId: input.spaceId, room: { kind: room.kind, channelId: room.channelId } };
  }
  if (input.kind === "pins" || input.kind === "files") {
    // Nested inspectors must reference a conversation directly, never recursively nest.
    const nested = input.source;
    if (!record(nested) || !["dm", "group", "channel"].includes(String(nested.kind))) return null;
    const source = parseSource(nested);
    return source ? { kind: input.kind, source: source as ConversationSource } : null;
  }
  return null;
}
function parseRect(input: unknown): WorkspaceRect | null {
  if (!record(input) || !finite(input.x) || !finite(input.y) || !finite(input.width) || !finite(input.height)
    || input.width <= 0 || input.height <= 0 || Math.max(Math.abs(input.x), Math.abs(input.y), input.width, input.height) > 100_000) return null;
  return { x: input.x, y: input.y, width: input.width, height: input.height };
}
function parseTree(input: unknown, depth = 0, used = new Set<string>(), budget = { nodes: 0 }): WorkspaceNode | null | false {
  if (input === null) return null;
  if (++budget.nodes > 23 || depth > 11) return false;
  if (typeof input === "string") {
    if (!id(input) || used.has(`leaf:${input}`)) return false;
    used.add(`leaf:${input}`); return input;
  }
  if (!record(input) || !id(input.id) || used.has(`split:${input.id}`) || (input.axis !== "x" && input.axis !== "y")
    || !finite(input.ratio) || input.ratio <= 0 || input.ratio >= 1) return false;
  used.add(`split:${input.id}`);
  const a = parseTree(input.a, depth + 1, used, budget), b = parseTree(input.b, depth + 1, used, budget);
  if (a === false || a === null || b === false || b === null) return false;
  return { id: input.id, axis: input.axis, ratio: input.ratio, a, b };
}
function parseArrangement(input: Record<string, unknown>): WorkspaceArrangement | null {
  const root = parseTree(input.root);
  if (root === false || !record(input.floating) || (input.mode !== "master" && input.mode !== "dwindle")) return null;
  if (Object.keys(input.floating).length > MAX_WORKSPACE_WINDOWS) return null;
  const floating: Record<string, WorkspaceRect> = {};
  for (const [key, value] of Object.entries(input.floating)) {
    const rect = parseRect(value); if (!id(key) || !rect) return null; floating[key] = rect;
  }
  return { root, floating, mode: input.mode };
}
export function parseWorkspace(input: unknown): Workspace | null {
  if (!record(input) || !id(input.id) || !validWorkspaceName(input.name) || !record(input.windows)
    || typeof input.gaps !== "boolean" || (input.focusedId !== null && !id(input.focusedId))) return null;
  const arrangement = parseArrangement(input);
  if (!arrangement || Object.keys(input.windows).length > MAX_WORKSPACE_WINDOWS) return null;
  const windows: Workspace["windows"] = {}, seenSources = new Set<string>();
  for (const [key, value] of Object.entries(input.windows)) {
    if (!id(key) || !record(value) || value.id !== key || (value.title !== undefined && (typeof value.title !== "string" || value.title.length > 500))) return null;
    const source = parseSource(value.source); if (!source || seenSources.has(sourceKey(source))) return null;
    seenSources.add(sourceKey(source));
    windows[key] = { id: key, source, ...(typeof value.title === "string" ? { title: value.title } : {}) };
  }
  if (input.navCollapsed !== undefined && typeof input.navCollapsed !== "boolean") return null;
  const workspace: Workspace = { ...arrangement, id: input.id, name: input.name, windows,
    focusedId: input.focusedId as string | null, gaps: input.gaps,
    ...(typeof input.navCollapsed === "boolean" ? { navCollapsed: input.navCollapsed } : {}) };
  if (!workspaceInvariant(workspace)) return null;
  if (input.promoted !== undefined) {
    if (!record(input.promoted) || !id(input.promoted.id) || !windows[input.promoted.id] || !record(input.promoted.previous)) return null;
    const previous = parseArrangement(input.promoted.previous);
    if (!previous || !workspaceInvariant({ ...workspace, ...previous })) return null;
    workspace.promoted = { id: input.promoted.id, previous };
  }
  return workspace;
}
export function parseWorkspaceDocument(raw: string): WorkspaceDocument | null {
  if (new TextEncoder().encode(raw).length > WORKSPACE_MAX_BYTES) return null;
  let input: unknown; try { input = JSON.parse(raw); } catch { return null; }
  if (!record(input) || input.version !== 1 || !id(input.activeWorkspaceId) || !Array.isArray(input.order)
    || input.order.length < 1 || input.order.length > MAX_WORKSPACES || !record(input.workspaces) || !Array.isArray(input.templates)
    || input.templates.length > MAX_WORKSPACE_TEMPLATES || Object.keys(input.workspaces).length !== input.order.length) return null;
  const order: string[] = [], workspaces: Record<string, Workspace> = {};
  for (const key of input.order) {
    if (!id(key) || order.includes(key)) return null;
    const workspace = parseWorkspace(input.workspaces[key]);
    if (!workspace || workspace.id !== key) return null;
    order.push(key); workspaces[key] = workspace;
  }
  if (!order.includes(input.activeWorkspaceId)) return null;
  const templates: WorkspaceDocument["templates"] = [];
  for (const template of input.templates) {
    if (!record(template) || !id(template.id) || templates.some(item => item.id === template.id) || !validWorkspaceName(template.name)) return null;
    const workspace = parseWorkspace(template.workspace); if (!workspace) return null;
    templates.push({ id: template.id, name: template.name, workspace });
  }
  return { version: 1, activeWorkspaceId: input.activeWorkspaceId, order, workspaces, templates };
}
