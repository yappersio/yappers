import { anatomyClass } from "../../anatomy";
import "./GameIcon.css";

import { gameIconDef, useGameIcons } from "./registry";
import type { GameIconDef } from "./types";

export interface GameIconProps {
  /** A key of the library (`curated.json`); an unknown or not yet loaded one draws an empty box. */
  id: string;
  /** Width and height in px. */
  size?: number;
  /** The accessible name. Without it the icon is decorative (`aria-hidden`). */
  title?: string;
  className?: string;
}

/**
 * A fantasy icon (T11) as an inline `<svg>` that takes the current text colour, so the place it
 * sits in colours it from its own tokens. The artwork arrives with the lazy registry
 * (`registry.ts`); until then, and for an unknown id, the box keeps its size and stays empty.
 * There is no `<title>` element: a name is the accessible name only, never a native tooltip.
 */
export function GameIcon({ id, size = 20, title, className }: GameIconProps) {
  const load = useGameIcons();
  const def = load.status === "ready" ? gameIconDef(load.icons, id) : null;
  return <GameIconSvg id={id} def={def} size={size} title={title} className={className} />;
}

interface GameIconSvgProps extends GameIconProps {
  def: GameIconDef | null;
}

/** The drawing for a caller that holds the definition already (the picker's grid). */
export function GameIconSvg({ id, def, size = 20, title, className }: GameIconSvgProps) {
  const named = title !== undefined && title !== "";
  return (
    <svg
      className={anatomyClass("game-icon", "root", className)}
      data-scope="game-icon"
      data-part="root"
      data-icon={id}
      data-state={def === null ? "empty" : "ready"}
      width={size}
      height={size}
      viewBox={def?.viewBox ?? "0 0 512 512"}
      fill="currentColor"
      role={named ? "img" : undefined}
      aria-label={named ? title : undefined}
      aria-hidden={named ? undefined : true}
      focusable={false}
    >
      {def?.paths.map((d, index) => <path key={index} d={d} />)}
    </svg>
  );
}
