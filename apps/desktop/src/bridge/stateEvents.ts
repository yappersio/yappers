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
  | { kind: "spacesDashboard" }
  | { kind: "spaceDashboard"; spaceId: string }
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
  return listen<unknown>(STATE_CHANGED_EVENT, (event) => {
    let parsed: AppInvalidatedEvent;
    try { parsed = parseInvalidation(event.payload); }
    catch (error) {
      if (error instanceof BridgeValidationError) {
        console.error("Invalidation dropped", error);
        return;
      }
      throw error;
    }
    onInvalidated(parsed);
  });
}

export function parseInvalidation(value: unknown): AppInvalidatedEvent {
  const event = record(value, "Invalidation");
  exactKeys(event, ["revision", "accountId", "sessionId", "full", "fullCause", "scopes"],
    "Invalidation");
  assertSafeCount(event.revision, "Invalidation revision");
  assertSafeCount(event.sessionId, "Invalidation session");
  assertOptionalScopedId(event.accountId, "Invalidation account");
  assertBoolean(event.full, "Invalidation full");
  if (event.fullCause !== null) {
    assertClosedValue(event.fullCause, ["overflow", "lag", "command"], "Full cause");
  }
  if (event.full !== (event.fullCause !== null)) {
    throw new BridgeValidationError("Invalidation full cause mismatch");
  }
  const rows = array(event.scopes, "Invalidation scopes");
  if (rows.length > 64) throw new BridgeValidationError("Too many invalidation scopes");
  const scopes = rows.flatMap((scope) => {
    try { return [parseScope(scope)]; }
    catch (error) {
      if (!(error instanceof BridgeValidationError)) throw error;
      console.error("Invalidation scope dropped", error);
      return [];
    }
  });
  return { revision: event.revision, accountId: event.accountId, sessionId: event.sessionId,
    full: event.full, fullCause: event.fullCause, scopes };
}

const SCOPE_FIELDS = {
  account: [], profilePhoto: ["accountId"], dmHistory: [], conversation: ["peerAccountId"],
  activity: [], delivery: ["peerAccountId", "deliveryId"], spaceList: [], spacesDashboard: [], spaceDashboard: ["spaceId"], space: ["spaceId"],
  spaceReports: ["spaceId"], spaceChannel: ["spaceId", "channelId"], spacePresence: ["spaceId"],
  spaceMemberProfiles: ["spaceId", "accountIds"], messageClock: [], mirror: [],
} satisfies {
  [K in InvalidationScope["kind"]]:
    readonly Exclude<keyof Extract<InvalidationScope, { kind: K }>, "kind">[];
};

function parseScope(value: unknown): InvalidationScope {
  const scope = record(value, "Invalidation scope");
  if (typeof scope.kind !== "string" || !Object.hasOwn(SCOPE_FIELDS, scope.kind)) {
    const kind = typeof scope.kind === "string" ? scope.kind : "invalid kind";
    throw new BridgeValidationError(`Unknown invalidation scope: ${kind}`);
  }
  const fields = SCOPE_FIELDS[scope.kind as InvalidationScope["kind"]];
  exactKeys(scope, ["kind", ...fields], "Invalidation scope");
  for (const field of fields) {
    if (field === "accountIds") {
      if (scope.accountIds === null) continue;
      const ids = array(scope.accountIds, "Profile accounts");
      if (ids.length > 64) throw new BridgeValidationError("Too many profile accounts");
      ids.forEach((id) => assertScopedId(id, "Profile account"));
    } else if (field === "deliveryId") assertShortId(scope[field], field);
    else assertScopedId(scope[field], field);
  }
  return scope as unknown as InvalidationScope;
}
