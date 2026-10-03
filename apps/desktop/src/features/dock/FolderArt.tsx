import "./folderArt.css";

import { Folder } from "lucide-react";
import { useEffect, useState, type CSSProperties } from "react";

import type { ScopedSpaceAvatarSummary } from "../../bridge/scopedSpacesBridge";
import { userTextLang } from "../../shared/theme/userTextLang";
import { GameIconWithFallback } from "../../shared/ui/icons/game/GameIconWithFallback";
import { useSpaceImage } from "../scopedSpaces/spaceImages";
import { createFolderArtPhotoLease } from "./folderArtPhotoLease";
import { useFolderArt } from "./folderArtStore";

/** What the lease answered for `source`: its `blob:` URL, or `null` when it did not decode. */
interface ShownPhoto {
  source: string | null;
  url: string | null;
}

/** The stored photo's `blob:` URL; `undefined` until the lease for this `source` answered. */
function useFolderArtPhotoUrl(source: string | null): string | null | undefined {
  const [lease] = useState(createFolderArtPhotoLease);
  const [shown, setShown] = useState<ShownPhoto>({ source: null, url: null });
  useEffect(() => {
    setShown({ source, url: lease.show(source) });
  }, [lease, source]);
  useEffect(() => () => lease.release(), [lease]);
  return shown.source === source ? shown.url : undefined;
}

/** One Space of a folder's mini grid. */
export interface FolderGridSpace {
  spaceId: string;
  name: string;
  code: string;
  avatar: ScopedSpaceAvatarSummary | null;
}

/**
 * A folder's colour, derived from its id (the Dock document stores none): a hue every look
 * tints the folder tile and the open folder's backdrop with (`--folder-hue`).
 */
export function folderHue(folderId: string): number {
  let hash = 0;
  for (const char of folderId) hash = (hash * 31 + char.codePointAt(0)!) >>> 0;
  return hash % 360;
}

export function folderTintStyle(folderId: string): CSSProperties {
  return { "--folder-hue": String(folderHue(folderId)) } as CSSProperties;
}

function GridCell({ space }: { space: FolderGridSpace }) {
  const { url } = useSpaceImage(space.spaceId, space.avatar);
  return (
    <span data-scope="folder-art" data-part="cell"
      className="hub-has-scope hub-scope-folder-art hub-has-part hub-part-cell"
    >
      {url === null ? (
        <span data-scope="folder-art" data-part="initial" lang={userTextLang(space.name)}
          className="hub-has-scope hub-scope-folder-art hub-has-part hub-part-initial"
        >
          {Array.from(space.code || space.name)[0] ?? ""}
        </span>
      ) : (
        <img src={url} alt="" draggable={false} />
      )}
    </span>
  );
}

/**
 * A folder's art: the photo or icon the person chose for it on this device, else (Discord's
 * convention) a 2 x 2 grid of its first four Spaces, or the folder glyph while it has none.
 */
export function FolderArtGlyph({ accountId, folderId, size = 18, spaces }: {
  accountId: string; folderId: string; size?: number; spaces?: readonly FolderGridSpace[];
}) {
  const art = useFolderArt(accountId, folderId);
  const url = useFolderArtPhotoUrl(art?.kind === "photo" ? art.url : null);
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const photo = art?.kind === "photo" && url !== null && url !== failedUrl;
  const grid = art === undefined && spaces !== undefined && spaces.length > 0 ? spaces.slice(0, 4) : null;
  return (
    <span data-scope="folder-art" data-part="root" data-photo={photo ? "" : undefined}
      data-grid={grid === null ? undefined : grid.length} aria-hidden="true"
      className="hub-has-scope hub-scope-folder-art hub-has-part hub-part-root"
    >
      {photo ? (
        url === undefined ? null : <img src={url} alt="" onError={() => setFailedUrl(url)} />
      ) : grid !== null ? (
        <span data-scope="folder-art" data-part="grid"
          className="hub-has-scope hub-scope-folder-art hub-has-part hub-part-grid"
        >
          {grid.map((space) => <GridCell key={space.spaceId} space={space} />)}
        </span>
      ) : (
        <GameIconWithFallback id={art?.kind === "icon" ? art.iconId : null} size={size}
          fallback={<Folder size={size} aria-hidden="true" />} />
      )}
    </span>
  );
}
