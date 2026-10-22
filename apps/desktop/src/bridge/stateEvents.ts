import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export const STATE_CHANGED_EVENT = "app-state-changed";

export type InvalidationScope =
  | { kind: "account" }
  | { kind: "profilePhoto"; accountId: string }
  | { kind: "dmHistory" }
  | { kind: "conversation"; peerAccountId: string }
  | { kind: "activity" }
  | {
      kind: "delivery";
      peerAccountId: string;
      deliveryId: string;
    }
  | { kind: "spaceList" }
  | { kind: "space"; spaceId: string }
  | { kind: "spaceChannel"; spaceId: string; channelId: string }
  | { kind: "spacePresence"; spaceId: string }
  | { kind: "messageClock" }
  | { kind: "mirror" };

export interface AppInvalidatedEvent {
  revision: number;
  accountId: string | null;
  sessionId: number;
  full: boolean;
  scopes: InvalidationScope[];
}

export function needsSnapshot(currentRevision: number, eventRevision: number): boolean {
  return eventRevision > currentRevision;
}

export function listenForInvalidations(
  onInvalidated: (event: AppInvalidatedEvent) => void,
): Promise<UnlistenFn> {
  return listen<AppInvalidatedEvent>(STATE_CHANGED_EVENT, (event) => {
    onInvalidated(event.payload);
  });
}
