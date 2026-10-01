import "./folderArt.css";

import { Folder } from "lucide-react";
import { useState } from "react";

import { GameIconWithFallback } from "../../shared/ui/icons/game/GameIconWithFallback";
import { useFolderArt } from "./folderArtStore";

export function FolderArtGlyph({ accountId, folderId, size = 18 }: {
  accountId: string; folderId: string; size?: number;
}) {
  const art = useFolderArt(accountId, folderId);
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  return (
    <span data-scope="folder-art" data-part="root" data-photo={art?.kind === "photo" ? "" : undefined} aria-hidden="true">
      {art?.kind === "photo" && art.url !== failedUrl ? (
        <img src={art.url} alt="" onError={() => setFailedUrl(art.url)} />
      ) : (
        <GameIconWithFallback id={art?.kind === "icon" ? art.iconId : null} size={size}
          fallback={<Folder size={size} aria-hidden="true" />} />
      )}
    </span>
  );
}
