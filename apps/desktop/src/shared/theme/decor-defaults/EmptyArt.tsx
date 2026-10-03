// Default empty-state art (design-system 2.7, 11.8): the reserved box only, so
// an empty state keeps its geometry before a pack's art kit has loaded. The
// art a pack draws inside it carries `data-decor`; the box itself stays.

import type { EmptyArtKind } from "../decorSlots";

export function EmptyArt({ kind, size }: { kind: EmptyArtKind; size: "inline" | "panel" | "page" }) {
  return (
    <span
      aria-hidden="true"
      data-scope="empty-art"
      data-part="root"
      data-kind={kind}
      data-size={size}
      className="hub-has-scope hub-scope-empty-art hub-has-part hub-part-root"
    />
  );
}
