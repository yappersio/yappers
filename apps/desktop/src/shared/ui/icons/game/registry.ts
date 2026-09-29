// The lazy loader of the fantasy icon registry. `icons.ts` holds ~450 KB of path data, so it is
// imported dynamically: Vite splits it into a chunk of its own that the first `GameIcon` (or
// the picker) fetches, and the main bundle never carries it. One load serves every consumer;
// components read it through `useGameIcons`, which re-renders them when it lands.

import { useSyncExternalStore } from "react";

import type { GameIconDef, GameIconRegistry } from "./types";

export type GameIconsLoad =
  | { readonly status: "loading" }
  | { readonly status: "failed" }
  | { readonly status: "ready"; readonly icons: GameIconRegistry };

const LOADING: GameIconsLoad = { status: "loading" };
const FAILED: GameIconsLoad = { status: "failed" };

let current: GameIconsLoad = LOADING;
let pending: Promise<GameIconRegistry> | null = null;
const listeners = new Set<() => void>();

function publish(next: GameIconsLoad): void {
  current = next;
  for (const listener of listeners) listener();
}

/**
 * Loads the registry once and resolves with it; a failed load can be retried by calling again.
 * Ids reach the UI from stored and peer data: look them up with `gameIconDef`, never by index.
 */
export function loadGameIcons(): Promise<GameIconRegistry> {
  if (pending === null) {
    if (current.status === "failed") publish(LOADING);
    pending = import("./icons").then(
      (module) => {
        publish({ status: "ready", icons: module.GAME_ICONS });
        return module.GAME_ICONS;
      },
      (error: unknown) => {
        pending = null;
        publish(FAILED);
        throw error;
      },
    );
  }
  return pending;
}

/** The icon with this id, or null: an id from stored or peer data may name an icon that is gone. */
export function gameIconDef(icons: GameIconRegistry, id: string): GameIconDef | null {
  return Object.hasOwn(icons, id) ? icons[id] : null;
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (current.status !== "ready") loadGameIcons().catch(() => undefined);
  return () => {
    listeners.delete(listener);
  };
}

function snapshot(): GameIconsLoad {
  return current;
}

/**
 * The registry's load state. The first subscriber starts the load; once it is `ready`, every
 * later render reads the registry synchronously, so an icon never flashes empty twice.
 */
export function useGameIcons(): GameIconsLoad {
  return useSyncExternalStore(subscribe, snapshot, snapshot);
}
