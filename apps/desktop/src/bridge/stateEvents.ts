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
  | { kind: "spaceReports"; spaceId: string }
  | { kind: "spaceChannel"; spaceId: string; channelId: string }
  | { kind: "spacePresence"; spaceId: string }
  /** G7-01: these members' cards changed, nothing else of the Space; `accountIds` null for many. */
  | { kind: "spaceMemberProfiles"; spaceId: string; accountIds: string[] | null }
  | { kind: "messageClock" }
  | { kind: "mirror" };

/**
 * Why an event is full. After an `overflow` (more scopes than an event names) or a `lag` (events
 * were lost) anything may have arrived; after a `command` only what this device itself did has
 * changed.
 */
export type FullCause = "overflow" | "lag" | "command";

export interface AppInvalidatedEvent {
  revision: number;
  accountId: string | null;
  sessionId: number;
  full: boolean;
  /** Set exactly when `full` is. */
  fullCause: FullCause | null;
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
