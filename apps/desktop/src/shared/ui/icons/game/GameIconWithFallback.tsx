import type { ReactNode } from "react";

import { GameIcon } from "./GameIcon";
import { gameIconDef, useGameIcons } from "./registry";

/**
 * Whether the library holds an icon id (`useGameIconStatus`): `loading` until the lazy registry
 * lands; `unknown` for no id, for an id the library does not have (stored and peer data outlive
 * the set that named them), and when the registry could not load at all.
 */
export type GameIconStatus = "loading" | "known" | "unknown";

export function useGameIconStatus(id: string | null): GameIconStatus {
  const load = useGameIcons();
  if (id === null) return "unknown";
  if (load.status === "loading") return "loading";
  if (load.status === "failed") return "unknown";
  return gameIconDef(load.icons, id) === null ? "unknown" : "known";
}

export interface GameIconWithFallbackProps {
  /** A library key from stored or peer data, or `null` for none. */
  id: string | null;
  /** Drawn instead of the icon for no id and for an id the library does not have. */
  fallback: ReactNode;
  /** Width and height in px of the icon and of its place while the registry loads. */
  size?: number;
  /** The accessible name of the icon; decorative without it. */
  title?: string;
  className?: string;
}

/**
 * A `GameIcon` for an id that may not exist: the fallback stands in for no id and for an unknown
 * one. While the registry loads the icon's place stays an empty box of its size, so the glyph does
 * not flash from the fallback to the artwork.
 */
export function GameIconWithFallback({ id, fallback, size, title, className }: GameIconWithFallbackProps) {
  const status = useGameIconStatus(id);
  if (id === null || status === "unknown") return <>{fallback}</>;
  return <GameIcon id={id} size={size} title={title} className={className} />;
}
