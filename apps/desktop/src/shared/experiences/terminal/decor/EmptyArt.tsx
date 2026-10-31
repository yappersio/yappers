import type { DecorSlotProps } from "../../../theme/decorSlots";
import { renderEmpty } from "../art/renderEmpty";

export function EmptyArt({ kind, size }: DecorSlotProps["EmptyArt"]) {
  return <span data-scope="empty-art" data-part="root" data-kind={kind} data-size={size}
    className="hub-scope-empty-art hub-part-root" aria-hidden="true"
    dangerouslySetInnerHTML={{ __html: renderEmpty(kind, "terminal-dark", size) }} />;
}
