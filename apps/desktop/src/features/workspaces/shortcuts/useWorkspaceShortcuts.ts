import { useEffect, useRef } from "react";
import { registerShortcut } from "../../../app/shell/shortcuts";
import { useScopedVoiceStore } from "../../scopedSpaces/scopedVoiceStore";
import { bindingConflict, WORKSPACE_COMMANDS, type WorkspaceCommand } from "./commands";
import { useWorkspaceShortcutState, workspaceShortcutStore } from "./shortcutStore";

/** The existing capture registry owns IME, editable, modal, lock and recorder guards. */
export function useWorkspaceShortcuts(accountId: string, onCommand: (command: WorkspaceCommand) => void, enabled = true): void {
  const state = useWorkspaceShortcutState();
  const voiceBinding = useScopedVoiceStore(value => value.shortcut.binding);
  const callback = useRef(onCommand); callback.current = onCommand;
  useEffect(() => workspaceShortcutStore.hydrate(accountId), [accountId]);
  useEffect(() => {
    if (!enabled || !state.hydrated || state.accountId !== accountId) return;
    const disposers = WORKSPACE_COMMANDS.flatMap(command => {
      const keys = state.bindings[command];
      if (keys === null || bindingConflict(command, keys, state.bindings, voiceBinding)) return [];
      return [registerShortcut({ id: `workspace.${command}`, scope: "route", keys: [keys], editable: false, modal: false, repeat: false,
        run: () => { callback.current(command); } })];
    });
    return () => { disposers.forEach(dispose => dispose()); };
  }, [accountId, enabled, state.accountId, state.bindings, state.hydrated, voiceBinding]);
}
