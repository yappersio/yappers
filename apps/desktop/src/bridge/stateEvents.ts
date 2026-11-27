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
  /** B4: these members' rows changed; `accountIds` null for more than one scope names. */
  | { kind: "spaceMembers"; spaceId: string; accountIds: string[] | null }
  | { kind: "spaceRoles"; spaceId: string }
  | { kind: "spaceChannels"; spaceId: string }
  | { kind: "spaceModeration"; spaceId: string }
  | { kind: "spaceReports"; spaceId: string }
  /** B5: `mentionsReader` (present only when true): the change includes a new mention of the reader. */
  | { kind: "spaceChannel"; spaceId: string; channelId: string; mentionsReader?: true }
  /**
   * A message of another account first arrived in a thread the reader follows, or mentions the
   * reader (even in one it does not follow); `thread` is the thread's anchor.
   */
  | { kind: "spaceThread"; spaceId: string; channelId: string; thread: string; mention?: true }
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

type InvalidationHandler = (event: AppInvalidatedEvent) => void;

/**
 * Every subscriber shares one native `app-state-changed` listener, which parses each payload once
 * and hands it on in subscription order. It is listened to while anyone subscribes.
 */
const handlers = new Set<{ run: InvalidationHandler }>();
let shared: Promise<UnlistenFn> | null = null;
/** The native unlistener once `shared` resolved, so the last unsubscription stops it at once. */
let sharedStop: UnlistenFn | null = null;

function dispatch(payload: unknown): void {
  let parsed: AppInvalidatedEvent;
  try { parsed = parseInvalidation(payload); }
  catch (error) {
    if (error instanceof BridgeValidationError) {
      console.error("Invalidation dropped", error);
      return;
    }
    throw error;
  }
  for (const handler of [...handlers]) {
    // A handler that throws must not keep the event from the ones after it.
    try { handler.run(parsed); }
    catch (error) { queueMicrotask(() => { throw error; }); }
  }
}

function stopShared(): void {
  const stopping = shared, stop = sharedStop;
  shared = null;
  sharedStop = null;
  if (stop !== null) stop();
  else void stopping?.then((unlisten) => unlisten(), () => undefined);
}

function startShared(): Promise<UnlistenFn> {
  const started = listen<unknown>(STATE_CHANGED_EVENT, (event) => dispatch(event.payload));
  void started.then((unlisten) => { if (shared === started) sharedStop = unlisten; }, () => undefined);
  return started;
}

export function listenForInvalidations(onInvalidated: InvalidationHandler): Promise<UnlistenFn> {
  const handler = { run: onInvalidated };
  handlers.add(handler);
  const started = shared ?? (shared = startShared());
  let stopped = false;
  const unlisten: UnlistenFn = () => {
    if (stopped) return;
    stopped = true;
    handlers.delete(handler);
    if (handlers.size === 0 && shared === started) stopShared();
  };
  return started.then(() => unlisten, (error: unknown) => {
    handlers.delete(handler);
    if (shared === started) shared = null;
    throw error;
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
  spaceMembers: ["spaceId", "accountIds"], spaceRoles: ["spaceId"], spaceChannels: ["spaceId"],
  spaceModeration: ["spaceId"], spaceReports: ["spaceId"],
  spaceChannel: ["spaceId", "channelId", "mentionsReader"], spacePresence: ["spaceId"],
  spaceThread: ["spaceId", "channelId", "thread", "mention"],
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
  const fields: readonly string[] = SCOPE_FIELDS[scope.kind as InvalidationScope["kind"]];
  const present = fields.filter(
    (field) => (field !== "mentionsReader" && field !== "mention") || Object.hasOwn(scope, field),
  );
  exactKeys(scope, ["kind", ...present], "Invalidation scope");
  for (const field of present) {
    if (field === "mentionsReader" || field === "mention") {
      if (scope[field] !== true) throw new BridgeValidationError(`${field} is invalid`);
      continue;
    }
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

/**
 * A full event that may carry news from elsewhere: an overflow or a lag. A full event after this
 * device's own command changed only what that command did, which a reader of one Space, the
 * message clock or the mirror never shows.
 */
export function fullFromElsewhere(event: AppInvalidatedEvent): boolean {
  return event.full && event.fullCause !== "command";
}
