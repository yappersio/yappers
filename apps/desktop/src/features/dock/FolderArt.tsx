import "./folderArt.css";

import { Folder } from "lucide-react";
import { useEffect, useState } from "react";

import { GameIconWithFallback } from "../../shared/ui/icons/game/GameIconWithFallback";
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

export function FolderArtGlyph({ accountId, folderId, size = 18 }: {
  accountId: string; folderId: string; size?: number;
}) {
  const art = useFolderArt(accountId, folderId);
  const url = useFolderArtPhotoUrl(art?.kind === "photo" ? art.url : null);
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const photo = art?.kind === "photo" && url !== null && url !== failedUrl;
  return (
    <span data-scope="folder-art" data-part="root" data-photo={photo ? "" : undefined} aria-hidden="true">
      {photo ? (
        url === undefined ? null : <img src={url} alt="" onError={() => setFailedUrl(url)} />
      ) : (
        <GameIconWithFallback id={art?.kind === "icon" ? art.iconId : null} size={size}
          fallback={<Folder size={size} aria-hidden="true" />} />
      )}
    </span>
  );
}
