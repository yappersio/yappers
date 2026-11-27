// The slash commands of a Space's bots, read once each and kept for a minute: the composer's slash
// menu and a bot's profile card read them here (docs/design/bot-accounts.md, "Commands").

import { useEffect } from "react";
import { useStore } from "zustand";
import { useShallow } from "zustand/react/shallow";
import { createStore } from "zustand/vanilla";

import { scopedBotCommands, type BotCommand } from "../../../bridge/scopedBotCommandsBridge";

export interface BotCommandsEntry {
  status: "loading" | "ready" | "none" | "notDownloaded" | "error";
  commands: readonly BotCommand[];
  atMs: number;
}

/** How long a read stays fresh. */
const FRESH_MS = 60_000;

export const botCommandsStore = createStore<{ entries: Readonly<Record<string, BotCommandsEntry>> }>(() => ({
  entries: {},
}));

const keyOf = (spaceId: string, accountId: string) => `${spaceId}:${accountId}`;

function put(key: string, entry: BotCommandsEntry): void {
  botCommandsStore.setState((state) => ({ entries: { ...state.entries, [key]: entry } }));
}

/** Reads `accountId`'s commands in `spaceId` unless a fresh or running read holds them. */
export function requestBotCommands(spaceId: string, accountId: string, nowMs = Date.now()): void {
  const key = keyOf(spaceId, accountId);
  const held = botCommandsStore.getState().entries[key];
  if (held !== undefined && (held.status === "loading" || nowMs - held.atMs < FRESH_MS)) return;
  put(key, { status: "loading", commands: held?.commands ?? [], atMs: nowMs });
  scopedBotCommands(spaceId, accountId).then(
    (read) => put(key, { status: read.status, commands: read.commands, atMs: Date.now() }),
    () => put(key, { status: "error", commands: held?.commands ?? [], atMs: Date.now() }),
  );
}

/** Forgets every read: another account's Spaces are not these. */
export function resetBotCommands(): void {
  botCommandsStore.setState({ entries: {} });
}

/** The commands of `accountIds` in `spaceId`, read when first asked for. */
export function useBotCommands(spaceId: string, accountIds: readonly string[]): readonly (BotCommandsEntry | undefined)[] {
  const joined = accountIds.join(",");
  useEffect(() => {
    for (const accountId of joined.split(",")) if (accountId !== "") requestBotCommands(spaceId, accountId);
  }, [joined, spaceId]);
  return useStore(botCommandsStore, useShallow((state) => accountIds.map((accountId) => state.entries[keyOf(spaceId, accountId)])));
}
