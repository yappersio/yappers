import { useSyncExternalStore } from "react";
import { dockWindow, insertWindow, removeWindow } from "../model/tree";
import { gatherSpaceRooms, showSpaceRoom, spaceRoomOf, spaceWindowId } from "../model/spaceWindows";
import { MAX_WORKSPACES, MAX_WORKSPACE_TEMPLATES, sourceKey, type AddWindowOptions, type SpaceRoom, type Workspace, type WorkspaceDocument, type WorkspaceSource } from "../model/types";
import { createWorkspace, createWorkspaceDocument, parseWorkspace, parseWorkspaceDocument, validWorkspaceName, WORKSPACE_MAX_BYTES, workspaceStorageKey } from "./persistence";
import { accountStorage } from "../../../shared/storage/scopedStorage";
import type { Locale } from "../../../i18n/locale";

export interface WorkspaceState { accountId: string | null; document: WorkspaceDocument; hydrated: boolean; error: "read" | "write" | "invalid" | null }
export interface WorkspaceStorage { getItem(key: string): string | null; setItem(key: string, value: string): void }
let sequence = 0;
const uniqueId = (prefix: string) => `${prefix}-${typeof crypto !== "undefined" && typeof crypto.randomUUID === "function" ? crypto.randomUUID() : `${Date.now().toString(36)}-${++sequence}`}`;

export function createWorkspaceStore(getStorage: () => WorkspaceStorage = () => accountStorage) {
  let state: WorkspaceState = { accountId: null, document: createWorkspaceDocument(), hydrated: false, error: null };
  const listeners = new Set<() => void>();
  function publish(next: WorkspaceState) { if (next === state) return; state = next; listeners.forEach(listener => listener()); }
  function commit(document: WorkspaceDocument): boolean {
    if (!state.hydrated || !state.accountId || document === state.document) return false;
    let error: WorkspaceState["error"] = null;
    try { const raw = JSON.stringify(document); if (new TextEncoder().encode(raw).length > WORKSPACE_MAX_BYTES) throw new Error("workspace_too_large"); getStorage().setItem(workspaceStorageKey(state.accountId), raw); }
    catch { error = "write"; }
    // Preserve a working in-memory layout if the account's storage fails; retryWrite is explicit.
    publish({ ...state, document, error }); return true;
  }
  const store = {
    getSnapshot: () => state,
    subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    hydrate(accountId: string, locale: Locale = "en") {
      if (state.accountId === accountId && state.hydrated) return;
      let document = createWorkspaceDocument(locale), error: WorkspaceState["error"] = null;
      try { const raw = getStorage().getItem(workspaceStorageKey(accountId)); if (raw !== null) { const parsed = parseWorkspaceDocument(raw); if (parsed) document = parsed; else error = "invalid"; } }
      catch { error = "read"; }
      publish({ accountId, document, hydrated: true, error });
    },
    active(): Workspace { return state.document.workspaces[state.document.activeWorkspaceId]; },
    selectWorkspace(id: string) { if (state.document.workspaces[id] && id !== state.document.activeWorkspaceId) commit({ ...state.document, activeWorkspaceId: id }); },
    updateWorkspace(id: string, update: (workspace: Workspace) => Workspace): boolean {
      const current = state.document.workspaces[id]; if (!current) return false;
      const next = update(current); if (next === current || next.id !== id || parseWorkspace(next) === null) return false;
      return commit({ ...state.document, workspaces: { ...state.document.workspaces, [id]: next } });
    },
    addWindow(source: WorkspaceSource, options: AddWindowOptions = {}): string | null {
      const id = options.workspaceId ?? state.document.activeWorkspaceId, workspace = state.document.workspaces[id];
      if (!workspace || !state.hydrated) return null;
      const existing = Object.values(workspace.windows).find(window => sourceKey(window.source) === sourceKey(source));
      if (existing) { store.updateWorkspace(id, current => ({ ...current, focusedId: existing.id })); return existing.id; }
      // A room of a Space this canvas holds whole shows in that Space's window (`spaceWindows.ts`).
      const room = spaceRoomOf(source), host = room === null ? null : spaceWindowId(workspace, room.spaceId);
      if (room !== null && host !== null) { store.updateWorkspace(id, current => ({ ...showSpaceRoom(current, host, room.room), focusedId: host })); return host; }
      if (source.kind === "space") {
        const gathered = gatherSpaceRooms(workspace, source, options.title);
        if (gathered !== null) return store.updateWorkspace(id, () => gathered.workspace) ? gathered.windowId : null;
      }
      const windowId = uniqueId("window"), window = { id: windowId, source, ...(options.title === undefined ? {} : { title: options.title }) };
      const inserted = insertWindow(workspace, window, options);
      if (inserted === workspace) return null;
      // Reuse insertion's admission/limit checks, but dock against the original
      // arrangement so a temporary leaf insert cannot rebalance an unrelated stack.
      const next = options.dockEdge === undefined ? inserted
        : dockWindow({ ...workspace, windows: inserted.windows }, windowId, options.dockEdge, options.bounds, options.gap);
      return !store.updateWorkspace(id, () => next) ? null : windowId;
    },
    /** Space window `windowId` shows `room` (its tree's choice). */
    showSpaceRoom(windowId: string, room: SpaceRoom, workspaceId = state.document.activeWorkspaceId) { return store.updateWorkspace(workspaceId, current => showSpaceRoom(current, windowId, room)); },
    closeWindow(windowId: string, workspaceId = state.document.activeWorkspaceId) { return store.updateWorkspace(workspaceId, current => removeWindow(current, windowId)); },
    renameWorkspace(id: string, name: string) { return validWorkspaceName(name) && store.updateWorkspace(id, current => current.name === name ? current : { ...current, name }); },
    /** Folds or unfolds the Canvas page's left column on this account's layout (#206). */
    setNavCollapsed(id: string, collapsed: boolean) {
      return store.updateWorkspace(id, current => current.navCollapsed === collapsed ? current : { ...current, navCollapsed: collapsed });
    },
    /** Adds a canvas at the end of the strip and opens it; null at the cap. */
    addWorkspace(name: string): string | null {
      if (!state.hydrated || !validWorkspaceName(name) || state.document.order.length >= MAX_WORKSPACES) return null;
      const id = uniqueId("workspace");
      return commit({ ...state.document, activeWorkspaceId: id, order: [...state.document.order, id],
        workspaces: { ...state.document.workspaces, [id]: createWorkspace(id, name) } }) ? id : null;
    },
    /** Deletes a canvas (never the last one); deleting the open one opens its neighbour. */
    removeWorkspace(id: string): boolean {
      const { order, workspaces, activeWorkspaceId } = state.document;
      const index = order.indexOf(id);
      if (index < 0 || order.length <= 1) return false;
      const nextOrder = order.filter(key => key !== id);
      const { [id]: _removed, ...rest } = workspaces;
      const active = activeWorkspaceId === id ? nextOrder[Math.min(index, nextOrder.length - 1)] : activeWorkspaceId;
      return commit({ ...state.document, order: nextOrder, workspaces: rest, activeWorkspaceId: active });
    },
    saveTemplate(name: string, replaceId?: string): string | null {
      if (!validWorkspaceName(name) || !state.hydrated) return null;
      const existing = state.document.templates.find(template => template.id === replaceId);
      if (!existing && state.document.templates.length >= MAX_WORKSPACE_TEMPLATES) return null;
      const template = { id: existing?.id ?? uniqueId("template"), name, workspace: structuredClone(store.active()) };
      const templates = existing ? state.document.templates.map(item => item.id === existing.id ? template : item) : [...state.document.templates, template];
      return commit({ ...state.document, templates }) ? template.id : null;
    },
    applyTemplate(templateId: string, workspaceId = state.document.activeWorkspaceId) {
      const template = state.document.templates.find(item => item.id === templateId);
      if (!template) return false;
      return store.updateWorkspace(workspaceId, current => ({ ...structuredClone(template.workspace), id: current.id, name: current.name }));
    },
    removeTemplate(templateId: string) { return commit({ ...state.document, templates: state.document.templates.filter(item => item.id !== templateId) }); },
    /** #173: closes every window whose conversation `forget` names, in every workspace. */
    purgeSources(forget: (source: WorkspaceSource) => boolean): boolean {
      let changed = false;
      const workspaces = { ...state.document.workspaces };
      for (const [id, workspace] of Object.entries(workspaces)) {
        let next = workspace;
        for (const window of Object.values(workspace.windows)) {
          if (forget(window.source)) next = removeWindow(next, window.id);
        }
        if (next !== workspace) { workspaces[id] = next; changed = true; }
      }
      return changed && commit({ ...state.document, workspaces });
    },
    retryWrite() {
      if (!state.accountId || !state.hydrated) return false;
      try { getStorage().setItem(workspaceStorageKey(state.accountId), JSON.stringify(state.document)); publish({ ...state, error: null }); return true; }
      catch { publish({ ...state, error: "write" }); return false; }
    },
  };
  return store;
}

export const workspaceStore = createWorkspaceStore();
/** getSnapshot returns the same immutable object until a transaction is published. */
export function useWorkspaceState(): WorkspaceState {
  return useSyncExternalStore(workspaceStore.subscribe, workspaceStore.getSnapshot, workspaceStore.getSnapshot);
}
