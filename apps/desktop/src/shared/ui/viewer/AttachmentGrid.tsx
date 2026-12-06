// A message's pictures as one grid, as a chat app draws them: 2 side by side, 3 as one large
// tile with two stacked, 4 as two by two, and past four a "+N" on the fourth tile. The cells are
// equal and cover-cropped, the outer corners alone are rounded, and no tile carries a file row:
// its name, size and download show over the tile on hover. The viewer opened from any tile steps
// through all of the grid's pictures.

import { createContext, useCallback, useContext, useEffect, useMemo, useRef, type ReactNode } from "react";

import { useI18n } from "../../../i18n/I18nProvider";

/** How many tiles the grid shows; the rest are reached from the last one's "+N" and the viewer. */
export const ATTACHMENT_GRID_VISIBLE = 4;

/** What a tile of the grid knows of it. */
export interface AttachmentGridTile {
  index: number;
  count: number;
  /** Registers how this tile opens its viewer; returns the removal. */
  register(open: () => void): () => void;
  /** Opens the viewer of the tile `delta` places away, when there is one. */
  openSibling(delta: number): void;
}

const TileContext = createContext<AttachmentGridTile | null>(null);

/** The tile this attachment is in, or null when it stands alone. */
export function useAttachmentGridTile(): AttachmentGridTile | null {
  return useContext(TileContext);
}

/** How many tiles show, and how many hide behind the "+N". */
export function attachmentGridShape(count: number): { shown: number; more: number } {
  const shown = Math.min(count, ATTACHMENT_GRID_VISIBLE);
  return { shown, more: count - shown };
}

/** A picture the grid takes (GIFs animate in their own frame, so they stay out). */
function isGridPicture(attachment: { mediaType: string }): boolean {
  return attachment.mediaType.startsWith("image/") && attachment.mediaType !== "image/gif";
}

/**
 * A message's files: two or more pictures form one grid, then every other file is a row below it,
 * in the order sent. One picture stays as it is. Spaces, DMs and groups draw it the same way.
 */
export function renderAttachments<T extends { mediaType: string }>(
  attachments: readonly T[],
  renderAttachment: (attachment: T) => ReactNode,
): ReactNode {
  const pictures = attachments.filter(isGridPicture);
  if (pictures.length < 2) return <>{attachments.map(renderAttachment)}</>;
  return (
    <>
      <AttachmentGrid tiles={pictures.map(renderAttachment)} />
      {attachments.filter((attachment) => !isGridPicture(attachment)).map(renderAttachment)}
    </>
  );
}

export function AttachmentGrid({ tiles }: { tiles: readonly ReactNode[] }) {
  const { messages } = useI18n();
  const openers = useRef(new Map<number, () => void>());
  const count = tiles.length;
  const { shown, more } = attachmentGridShape(count);
  const register = useCallback((index: number, open: () => void) => {
    openers.current.set(index, open);
    return () => {
      if (openers.current.get(index) === open) openers.current.delete(index);
    };
  }, []);
  const openAt = useCallback((index: number) => {
    openers.current.get(index)?.();
  }, []);
  return (
    <div data-scope="attachment-grid" data-part="root" data-count={shown}
      className="hub-has-scope hub-scope-attachment-grid hub-has-part hub-part-root"
    >
      {tiles.map((tile, index) => (
        <GridTile key={index} index={index} count={count} register={register} openAt={openAt}>
          <div data-scope="attachment-grid" data-part="tile" data-hidden={index >= shown ? "" : undefined}
            className="hub-has-scope hub-scope-attachment-grid hub-has-part hub-part-tile"
          >
            {tile}
            {more > 0 && index === shown - 1 && (
              <button type="button" data-scope="attachment-grid" data-part="more"
                aria-label={messages.viewer.gridMore(more)} onClick={() => openAt(index)}
                className="hub-has-scope hub-scope-attachment-grid hub-has-part hub-part-more"
              >
                +{more}
              </button>
            )}
          </div>
        </GridTile>
      ))}
    </div>
  );
}

function GridTile({ index, count, register, openAt, children }: {
  index: number; count: number;
  register(index: number, open: () => void): () => void;
  openAt(index: number): void;
  children: ReactNode;
}) {
  const tile = useMemo<AttachmentGridTile>(() => ({
    index,
    count,
    register: (open) => register(index, open),
    openSibling: (delta) => {
      const next = index + delta;
      if (next >= 0 && next < count) openAt(next);
    },
  }), [count, index, openAt, register]);
  return <TileContext.Provider value={tile}>{children}</TileContext.Provider>;
}

/** Registers `open` with the grid the attachment is in, while it is in one. */
export function useRegisterGridOpen(tile: AttachmentGridTile | null, open: () => void): void {
  const latest = useRef(open);
  latest.current = open;
  const register = tile?.register;
  useEffect(() => register?.(() => latest.current()), [register]);
}
