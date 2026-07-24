import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export const STATE_CHANGED_EVENT = "app-state-changed";

export interface StateChangedEvent {
  revision: number;
}

export function needsSnapshot(currentRevision: number, eventRevision: number): boolean {
  return eventRevision > currentRevision;
}

export function listenForStateChanges(
  onRevision: (revision: number) => void,
): Promise<UnlistenFn> {
  return listen<StateChangedEvent>(STATE_CHANGED_EVENT, (event) => {
    onRevision(event.payload.revision);
  });
}
