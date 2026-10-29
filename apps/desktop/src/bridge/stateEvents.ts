import { BridgeValidationError } from "./commandErrors";
import { array, assertBoolean, assertClosedValue, assertOptionalScopedId, assertSafeCount,
  assertScopedId, assertShortId, exactKeys, record } from "./scopedValidation";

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
  return listen<unknown>(STATE_CHANGED_EVENT, (event) => {
    let parsed: AppInvalidatedEvent;
    try { parsed = parseInvalidation(event.payload); }
    catch (error) {
      if (error instanceof BridgeValidationError) return;
      throw error;
    }
    onInvalidated(parsed);
  });
}

export function parseInvalidation(value: unknown): AppInvalidatedEvent {
  const event = record(value, "Invalidation");
  exactKeys(event, ["revision", "accountId", "sessionId", "full", "fullCause", "scopes"], "Invalidation");
  assertSafeCount(event.revision, "Invalidation revision");
  assertSafeCount(event.sessionId, "Invalidation session");
  assertOptionalScopedId(event.accountId, "Invalidation account");
  assertBoolean(event.full, "Invalidation full");
  if (event.fullCause !== null) assertClosedValue(event.fullCause, ["overflow", "lag", "command"], "Full cause");
  if (event.full !== (event.fullCause !== null)) throw new BridgeValidationError("Invalidation full cause mismatch");
  const scopes = array(event.scopes, "Invalidation scopes").map(parseScope);
  if (scopes.length > 64) throw new BridgeValidationError("Too many invalidation scopes");
  return { revision: event.revision, accountId: event.accountId, sessionId: event.sessionId,
    full: event.full, fullCause: event.fullCause, scopes };
}

function parseScope(value: unknown): InvalidationScope {
  const scope = record(value, "Invalidation scope");
  switch (scope.kind) {
    case "account": case "dmHistory": case "activity": case "spaceList":
    case "messageClock": case "mirror":
      exactKeys(scope, ["kind"], "Invalidation scope"); break;
    case "profilePhoto":
      exactKeys(scope, ["kind", "accountId"], "Profile photo scope");
      assertScopedId(scope.accountId, "Profile account"); break;
    case "conversation": case "delivery":
      exactKeys(scope, ["kind", "peerAccountId", ...(scope.kind === "delivery" ? ["deliveryId"] : [])], "DM scope");
      assertScopedId(scope.peerAccountId, "Conversation peer");
      if (scope.kind === "delivery") assertShortId(scope.deliveryId, "Delivery id");
      break;
    case "space": case "spacePresence": case "spaceChannel": case "spaceMemberProfiles":
      exactKeys(scope, ["kind", "spaceId", ...(scope.kind === "spaceChannel" ? ["channelId"] : []),
        ...(scope.kind === "spaceMemberProfiles" ? ["accountIds"] : [])], "Space scope");
      assertScopedId(scope.spaceId, "Space id");
      if (scope.kind === "spaceChannel") assertScopedId(scope.channelId, "Channel id");
      if (scope.kind === "spaceMemberProfiles" && scope.accountIds !== null) {
        const ids = array(scope.accountIds, "Profile accounts");
        if (ids.length > 64) throw new BridgeValidationError("Too many profile accounts");
        ids.forEach((id) => assertScopedId(id, "Profile account"));
      }
      break;
    default: throw new BridgeValidationError("Unknown invalidation scope");
  }
  return scope as unknown as InvalidationScope;
}
