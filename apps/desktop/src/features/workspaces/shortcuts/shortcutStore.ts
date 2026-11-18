import { useSyncExternalStore } from "react";
import type { ShortcutKeys } from "../../../app/shell/shortcuts";
import { bindingConflict, DEFAULT_WORKSPACE_BINDINGS, parseBinding, WORKSPACE_COMMANDS, type VoiceBinding, type WorkspaceBindings, type WorkspaceCommand } from "./commands";
import { accountStorage } from "../../../shared/storage/scopedStorage";

export interface WorkspaceShortcutState { accountId: string | null; bindings: WorkspaceBindings; hydrated: boolean; error: boolean }
export const shortcutStorageKey = (accountId: string) => `hub.workspace-shortcuts.v1.${encodeURIComponent(accountId)}`;
export function parseBindings(raw: string): WorkspaceBindings | null {
  if (raw.length > 16_384) return null;
  let input: unknown; try { input = JSON.parse(raw); } catch { return null; }
  if (typeof input !== "object" || input === null || Array.isArray(input)) return null;
  const record = input as Record<string, unknown>;
  if (record.version !== 1 || typeof record.bindings !== "object" || record.bindings === null || Array.isArray(record.bindings)) return null;
  const values = record.bindings as Record<string, unknown>, bindings = { ...DEFAULT_WORKSPACE_BINDINGS };
  for (const command of WORKSPACE_COMMANDS) { const binding = parseBinding(values[command]); if (binding === false) return null; bindings[command] = binding; }
  for (const command of WORKSPACE_COMMANDS) if (bindings[command] && bindingConflict(command, bindings[command]!, bindings)) return null;
  return bindings;
}
export function createWorkspaceShortcutStore(getStorage: () => Pick<Storage, "getItem" | "setItem"> = () => accountStorage) {
  let state: WorkspaceShortcutState = { accountId: null, bindings: { ...DEFAULT_WORKSPACE_BINDINGS }, hydrated: false, error: false };
  const listeners = new Set<() => void>();
  const publish = (next: WorkspaceShortcutState) => { state = next; listeners.forEach(listener => listener()); };
  function save(bindings: WorkspaceBindings) {
    if (!state.accountId || !state.hydrated) return false;
    let error = false; try { getStorage().setItem(shortcutStorageKey(state.accountId), JSON.stringify({ version: 1, bindings })); } catch { error = true; }
    publish({ ...state, bindings, error }); return !error;
  }
  return {
    getSnapshot: () => state,
    subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    hydrate(accountId: string) {
      if (state.accountId === accountId && state.hydrated) return;
      let bindings = { ...DEFAULT_WORKSPACE_BINDINGS }, error = false;
      try { const raw = getStorage().getItem(shortcutStorageKey(accountId)); if (raw !== null) { const parsed = parseBindings(raw); if (parsed) bindings = parsed; else error = true; } } catch { error = true; }
      publish({ accountId, bindings, hydrated: true, error });
    },
    setBinding(command: WorkspaceCommand, binding: ShortcutKeys | null, voice?: VoiceBinding) {
      const conflict = binding && bindingConflict(command, binding, state.bindings, voice);
      if (conflict) return { ok: false as const, conflict };
      return { ok: save({ ...state.bindings, [command]: binding }), conflict: null };
    },
    resetDefaults() { return save({ ...DEFAULT_WORKSPACE_BINDINGS }); },
  };
}
export const workspaceShortcutStore = createWorkspaceShortcutStore();
export function useWorkspaceShortcutState(): WorkspaceShortcutState {
  return useSyncExternalStore(workspaceShortcutStore.subscribe, workspaceShortcutStore.getSnapshot, workspaceShortcutStore.getSnapshot);
}
