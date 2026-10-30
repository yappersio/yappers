import type { DecorSlotProps } from "../../../theme/decorSlots";
import { emptyPath, EMPTY_FRAME } from "../art/renderEmpty";

export function EmptyArt({ kind, size }: DecorSlotProps["EmptyArt"]) {
  return <span data-scope="empty-art" data-part="root" data-kind={kind} data-size={size}
    className="hub-scope-empty-art hub-part-root" aria-hidden="true">
    <svg viewBox="0 0 32 32" shapeRendering="crispEdges" fill="none" stroke="currentColor"
      data-decor="" strokeWidth="1"><path d={EMPTY_FRAME + emptyPath(kind)} /></svg>
  </span>;
}
