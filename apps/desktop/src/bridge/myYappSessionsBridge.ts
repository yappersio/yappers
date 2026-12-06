// My Yapps sessions (`src-tauri/src/webxdc/mod.rs`, `my_yapp_sessions`): the Yapp instances this
// account is part of in its DMs, groups and Space channels, most recently active first, one page
// at a time. Not the bundles the account added (`myYappsBridge.ts`).

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { BridgeValidationError } from "./commandErrors";
import { array, assertBoolean, assertSafeCount, assertScopedId, exactKeys, record } from "./scopedValidation";

const HEX_ID = /^[0-9a-f]{32}(?:[0-9a-f]{32})?$/u;
const CURSOR = /^[0-9]{1,20}:[0-9a-f]{32}$/u;

/** The host's event: a Yapp update arrived, so the list may have moved. */
export const MY_YAPPS_CHANGED_EVENT = "my-yapps-changed";

export type MyYappPlace =
  | { kind: "dm"; peerAccountId: string }
  | {
    kind: "channel";
    roomId: string;
    channelId: string;
    /** The group's or the Space's name. */
    spaceName: string;
    /** The channel's name in a Space; null in a group, whose one channel is its chat. */
    channelName: string | null;
    /** A Space app room: the room itself is the Yapp. */
    appRoom: boolean;
  };

export interface MyYappSession {
  /** The instance's opaque host handle. */
  instance: string;
  manifestName: string;
  iconHash: string | null;
  createdBy: string;
  place: MyYappPlace;
  /** The message that carries the Yapp, to scroll its chat to; null for an app room. */
  messageId: string | null;
  lastActivityMs: number;
  /** This exact device hosts the Yapp (ADR 0069 `isHost`). */
  isHost: boolean;
  /** An update is stored that no open view of this device has received yet. */
  hasUnseen: boolean;
  /** A newer Yappers wrote this Yapp; it never opens here. */
  needsNewer: boolean;
}

export interface MyYappSessionsPage {
  sessions: MyYappSession[];
  /** Pass to the next call; null at the end. */
  next: string | null;
}

const SESSION_KEYS = [
  "instance", "manifestName", "iconHash", "createdBy", "place", "messageId", "lastActivityMs", "isHost", "hasUnseen", "needsNewer",
] as const;

function text(value: unknown, field: string): string {
  if (typeof value !== "string") throw new BridgeValidationError(`${field} is invalid`);
  return value;
}

function parsePlace(value: unknown): MyYappPlace {
  const dto = record(value, "My Yapps place");
  if (dto.kind === "dm") {
    exactKeys(dto, ["kind", "peerAccountId"], "My Yapps place");
    assertScopedId(dto.peerAccountId, "My Yapps peer");
    return { kind: "dm", peerAccountId: dto.peerAccountId };
  }
  if (dto.kind === "channel") {
    exactKeys(dto, ["kind", "roomId", "channelId", "spaceName", "channelName", "appRoom"], "My Yapps place");
    assertScopedId(dto.roomId, "My Yapps room");
    assertScopedId(dto.channelId, "My Yapps channel");
    assertBoolean(dto.appRoom, "My Yapps appRoom");
    return {
      kind: "channel",
      roomId: dto.roomId,
      channelId: dto.channelId,
      spaceName: text(dto.spaceName, "My Yapps space name"),
      channelName: dto.channelName === null ? null : text(dto.channelName, "My Yapps channel name"),
      appRoom: dto.appRoom,
    };
  }
  throw new BridgeValidationError("My Yapps place is invalid");
}

export function parseMyYappSession(value: unknown): MyYappSession {
  const dto = record(value, "My Yapps session");
  exactKeys(dto, SESSION_KEYS, "My Yapps session");
  if (typeof dto.instance !== "string" || !HEX_ID.test(dto.instance)) {
    throw new BridgeValidationError("My Yapps instance is invalid");
  }
  assertScopedId(dto.createdBy, "My Yapps creator");
  assertSafeCount(dto.lastActivityMs, "My Yapps last activity");
  if (dto.messageId !== null && (typeof dto.messageId !== "string" || !HEX_ID.test(dto.messageId))) {
    throw new BridgeValidationError("My Yapps message is invalid");
  }
  assertBoolean(dto.isHost, "My Yapps isHost");
  assertBoolean(dto.hasUnseen, "My Yapps hasUnseen");
  assertBoolean(dto.needsNewer, "My Yapps needsNewer");
  return {
    instance: dto.instance,
    manifestName: text(dto.manifestName, "My Yapps name"),
    iconHash: dto.iconHash === null ? null : text(dto.iconHash, "My Yapps icon"),
    createdBy: dto.createdBy,
    place: parsePlace(dto.place),
    messageId: dto.messageId,
    lastActivityMs: dto.lastActivityMs,
    isHost: dto.isHost,
    hasUnseen: dto.hasUnseen,
    needsNewer: dto.needsNewer,
  };
}

export function parseMyYappSessionsPage(value: unknown): MyYappSessionsPage {
  const dto = record(value, "My Yapps page");
  exactKeys(dto, ["sessions", "next"], "My Yapps page");
  if (dto.next !== null && (typeof dto.next !== "string" || !CURSOR.test(dto.next))) {
    throw new BridgeValidationError("My Yapps cursor is invalid");
  }
  return {
    sessions: array(dto.sessions, "My Yapps sessions").map(parseMyYappSession),
    next: dto.next,
  };
}

/** One page of this account's Yapp sessions; `cursor` is the previous page's `next`. */
export async function listMyYappSessions(cursor: string | null = null): Promise<MyYappSessionsPage> {
  if (cursor !== null && !CURSOR.test(cursor)) throw new BridgeValidationError("My Yapps cursor is invalid");
  return parseMyYappSessionsPage(await invoke<unknown>("my_yapp_sessions", { cursor }));
}

/** Calls `onChange` whenever a Yapp update may have moved the list. */
export function listenMyYappsChanged(onChange: () => void): Promise<UnlistenFn> {
  return listen<unknown>(MY_YAPPS_CHANGED_EVENT, () => onChange());
}
