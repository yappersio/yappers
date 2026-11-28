import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { BridgeValidationError } from "./commandErrors";
import {
  assertBoolean,
  assertClosedValue,
  assertScopedId,
  exactKeys,
  record,
} from "./scopedValidation";

// Opt-in ephemeral DM pokes (`crates/hub-app/src/dm_poke.rs`, its desktop
// state in `src-tauri/src/state/dm_poke.rs`). A poke is live-only: it is never
// a stored message, mailbox item, queued send or retry.

export const DM_POKE_RECEIVED_EVENT = "dm-poke-received";

export const DM_POKE_OUTCOMES = [
  "written",
  "no_live_connection",
  "peer_does_not_accept",
  "cooldown",
] as const;

export type DmPokeOutcome = (typeof DM_POKE_OUTCOMES)[number];

export interface DmPokeState {
  accountId: string;
  peerAccountId: string;
  selfAcceptsPokes: boolean;
  accepted: boolean;
  peerAcceptsPokes: boolean;
  online: boolean;
  cooldownMs: number;
  muted: boolean;
}

export interface DmPokeResponse {
  accountId: string;
  sessionId: string;
  networkGeneration: string;
  outcome: DmPokeOutcome;
}

export interface DmPokeSettings {
  receivePokes: boolean;
}

export interface DmPokeReceived {
  accountId: string | null;
  sessionId: string;
  networkGeneration: string;
  pokeGeneration: string | null;
  peerAccountId: string | null;
  atMs: number;
}

const COUNTER_PATTERN = /^(?:0|[1-9][0-9]*)$/u;
const U64_MAX = 18_446_744_073_709_551_615n;

function assertCounter(value: unknown, field: string): asserts value is string {
  if (typeof value !== "string" || !COUNTER_PATTERN.test(value) || BigInt(value) > U64_MAX) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

function assertSafeCount(value: unknown, field: string): asserts value is number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

function parseDmPokeState(value: unknown): DmPokeState {
  const context = "DM poke state";
  const state = record(value, context);
  exactKeys(
    state,
    [
      "accountId",
      "peerAccountId",
      "selfAcceptsPokes",
      "accepted",
      "peerAcceptsPokes",
      "online",
      "cooldownMs",
      "muted",
    ],
    context,
  );
  assertScopedId(state.accountId, `${context} accountId`);
  assertScopedId(state.peerAccountId, `${context} peerAccountId`);
  assertBoolean(state.selfAcceptsPokes, `${context} selfAcceptsPokes`);
  assertBoolean(state.accepted, `${context} accepted`);
  assertBoolean(state.peerAcceptsPokes, `${context} peerAcceptsPokes`);
  assertBoolean(state.online, `${context} online`);
  assertSafeCount(state.cooldownMs, `${context} cooldownMs`);
  assertBoolean(state.muted, `${context} muted`);
  return {
    accountId: state.accountId,
    peerAccountId: state.peerAccountId,
    selfAcceptsPokes: state.selfAcceptsPokes,
    accepted: state.accepted,
    peerAcceptsPokes: state.peerAcceptsPokes,
    online: state.online,
    cooldownMs: state.cooldownMs,
    muted: state.muted,
  };
}

function parseDmPokeResponse(value: unknown): DmPokeResponse {
  const context = "DM poke response";
  const response = record(value, context);
  exactKeys(response, ["accountId", "sessionId", "networkGeneration", "outcome"], context);
  assertScopedId(response.accountId, `${context} accountId`);
  assertCounter(response.sessionId, `${context} sessionId`);
  assertCounter(response.networkGeneration, `${context} networkGeneration`);
  assertClosedValue(response.outcome, DM_POKE_OUTCOMES, `${context} outcome`);
  return {
    accountId: response.accountId,
    sessionId: response.sessionId,
    networkGeneration: response.networkGeneration,
    outcome: response.outcome,
  };
}

function parseDmPokeSettings(value: unknown): DmPokeSettings {
  const context = "DM poke settings";
  const settings = record(value, context);
  exactKeys(settings, ["receivePokes"], context);
  assertBoolean(settings.receivePokes, `${context} receivePokes`);
  return { receivePokes: settings.receivePokes };
}

export function parseDmPokeReceived(value: unknown): DmPokeReceived {
  const context = "DM poke event";
  const event = record(value, context);
  exactKeys(
    event,
    ["accountId", "sessionId", "networkGeneration", "pokeGeneration", "peerAccountId", "atMs"],
    context,
  );
  if (event.accountId !== null) assertScopedId(event.accountId, `${context} accountId`);
  assertCounter(event.sessionId, `${context} sessionId`);
  assertCounter(event.networkGeneration, `${context} networkGeneration`);
  if (event.pokeGeneration !== null) assertCounter(event.pokeGeneration, `${context} pokeGeneration`);
  if (event.peerAccountId !== null) assertScopedId(event.peerAccountId, `${context} peerAccountId`);
  assertSafeCount(event.atMs, `${context} atMs`);
  if (
    event.accountId === null ||
    event.pokeGeneration === null ||
    event.peerAccountId === null
  ) {
    throw new BridgeValidationError(`${context} binding is invalid`);
  }
  return {
    accountId: event.accountId,
    sessionId: event.sessionId,
    networkGeneration: event.networkGeneration,
    pokeGeneration: event.pokeGeneration,
    peerAccountId: event.peerAccountId,
    atMs: event.atMs,
  };
}

/** The sender gate for one friend: opt-in, online, cooldown and local mute. */
export async function getDmPokeState(peerAccountId: string): Promise<DmPokeState> {
  assertScopedId(peerAccountId, "peerAccountId");
  return invoke<unknown>("dm_poke_state", { peerAccountId }).then(parseDmPokeState);
}

/** Sends one ephemeral poke when every gate holds; never queues or retries. */
export async function sendDmPoke(peerAccountId: string): Promise<DmPokeResponse> {
  assertScopedId(peerAccountId, "peerAccountId");
  return invoke<unknown>("send_dm_poke", { peerAccountId }).then(parseDmPokeResponse);
}

/** This account's signed "Receive pokes" opt-in. */
export async function getPokeSettings(): Promise<DmPokeSettings> {
  return invoke<unknown>("dm_poke_settings").then(parseDmPokeSettings);
}

/** Republish the signed profile with the new opt-in; the command returns the fresh snapshot. */
export function setPokeReceive(receivePokes: boolean): Promise<unknown> {
  assertBoolean(receivePokes, "receivePokes");
  return invoke("set_poke_receive", { enabled: receivePokes });
}

/** Mute or unmute pokes from one friend; local only, never sent. */
export function setDmPokeMuted(
  peerAccountId: string,
  muted: boolean,
): Promise<DmPokeState> {
  assertScopedId(peerAccountId, "peerAccountId");
  assertBoolean(muted, "muted");
  return invoke<unknown>("set_dm_poke_muted", { peerAccountId, muted }).then(parseDmPokeState);
}

/** Hands on every well-formed `dm-poke-received` event. */
export function listenForDmPokes(
  onPoke: (event: DmPokeReceived) => void,
): Promise<UnlistenFn> {
  return listen<unknown>(DM_POKE_RECEIVED_EVENT, (event) => {
    let parsed: DmPokeReceived;
    try {
      parsed = parseDmPokeReceived(event.payload);
    } catch {
      return;
    }
    onPoke(parsed);
  });
}
