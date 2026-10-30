import { createContext, memo, useContext, useLayoutEffect, useState } from "react";
import { useStore } from "zustand";
import { scopedSpaceQueryStore } from "../../../../features/scopedSpaces/scopedSpaceQueryStore";
import { useSpaceIconUrl } from "../../../../features/scopedSpaces/spaceImages";
import { spaceArtStore } from "../../../../state/appearance/spaceArtStore";
import { catalogThumbnail } from "../../../ui/art/catalogImages";
import { LOOK_DEFAULT_IMAGE } from "../../../ui/art/catalogModel";
import type { DecorSlotProps } from "../../../theme/decorSlots";
import { PlanetAtlas, type PlanetMark } from "../art/planets";

const cache = new PlanetAtlas();
const DockMarks = createContext<ReadonlyMap<string, PlanetMark> | null | undefined>(undefined);

export function SpaceMarks({ accountId, ids, children }: DecorSlotProps["SpaceMarks"]) {
  const [marks, setMarks] = useState<ReadonlyMap<string, PlanetMark> | null>(null);
  useLayoutEffect(() => setMarks(cache.prepare(accountId, ids)), [accountId, ids]);
  return <DockMarks.Provider value={marks}>{children}</DockMarks.Provider>;
}

// Fallback children are replaced by generated art, so unread badges cannot invalidate the mark.
export const SpaceMark = memo(function SpaceMark({ spaceId }: DecorSlotProps["SpaceMark"]) {
  const batch = useContext(DockMarks);
  const account = useStore(scopedSpaceQueryStore, state => state.accountId);
  const [single, setSingle] = useState(() =>
    batch === undefined ? cache.read(account, spaceId) : undefined);
  useLayoutEffect(() => {
    if (batch === undefined) setSingle(cache.single(account, spaceId));
  }, [account, batch, spaceId]);
  const mark = batch === undefined ? single : batch?.get(spaceId);
  const chosen = useStore(spaceArtStore, state => state.entries[spaceId]);
  const picture = useSpaceIconUrl(spaceId) ?? (chosen &&
    chosen.id !== LOOK_DEFAULT_IMAGE["terminal-dark"] ? catalogThumbnail(chosen.id) : null);
  return picture ? <img className="terminal-space-mark" src={picture} alt="" draggable={false} /> :
    <svg className="terminal-space-mark" viewBox="0 0 32 32" shapeRendering="crispEdges"
      aria-hidden="true"><path fill="currentColor" d={mark?.path} /></svg>;
}, (previous, next) => previous.spaceId === next.spaceId);
