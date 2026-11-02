import type { CSSProperties } from "react";
import { createContext, memo, useContext, useId, useLayoutEffect, useState } from "react";
import { useStore } from "zustand";
import { scopedSpaceQueryStore } from "../../../../features/scopedSpaces/scopedSpaceQueryStore";
import { useSpaceIconUrl } from "../../../../features/scopedSpaces/spaceImages";
import { spaceArtStore } from "../../../../state/appearance/spaceArtStore";
import { catalogThumbnail } from "../../../ui/art/catalogImages";
import { LOOK_DEFAULT_IMAGE } from "../../../ui/art/catalogModel";
import type { DecorSlotProps } from "../../../theme/decorSlots";
import type { PlanetMark } from "../art/planets";
import { dockLayout, planetAtlas as cache } from "./planetLayout";
const DockMarks = createContext<ReadonlyMap<string, PlanetMark> | null | undefined>(undefined);

export function SpaceMarks({ accountId, ids, children }: DecorSlotProps["SpaceMarks"]) {
  const [marks, setMarks] = useState<ReadonlyMap<string, PlanetMark> | null>(null);
  useLayoutEffect(() => {
    const next = cache.prepare(accountId, ids);
    dockLayout.setState({ account: accountId, marks: next }); setMarks(next);
  }, [accountId, ids]);
  return <DockMarks.Provider value={marks}>{children}</DockMarks.Provider>;
}

// Fallback children are replaced by generated art, so unread badges cannot invalidate the mark.
export const SpaceMark = memo(function SpaceMark({ spaceId }: DecorSlotProps["SpaceMark"]) {
  const instance = useId();
  const batch = useContext(DockMarks);
  const account = useStore(scopedSpaceQueryStore, state => state.accountId);
  const [single, setSingle] = useState(() =>
    batch === undefined ? cache.read(account, spaceId) : undefined);
  useLayoutEffect(() => {
    if (batch === undefined) setSingle(cache.single(account, spaceId));
  }, [account, batch, spaceId]);
  const docked = useStore(dockLayout, state => batch === undefined && state.account === account
    ? state.marks.get(spaceId) : undefined);
  const mark = batch === undefined ? docked ?? single : batch?.get(spaceId);
  const shape = `${instance}-${spaceId}-${mark?.variant}`;
  const chosen = useStore(spaceArtStore, state => state.entries[spaceId]);
  const picture = useSpaceIconUrl(spaceId) ?? (chosen &&
    chosen.id !== LOOK_DEFAULT_IMAGE["terminal-dark"] ? catalogThumbnail(chosen.id) : null);
  return picture ? <img className="terminal-space-mark" src={picture} alt="" draggable={false} /> :
    <span className="terminal-space-mark terminal-seed-art" aria-hidden="true"
      style={{ "--terminal-art-mask": `url(#${shape}-clip)` } as CSSProperties}>
      <svg viewBox="0 0 32 32" shapeRendering="crispEdges">
        <path id={shape} fill="currentColor" d={mark?.path} />
        <clipPath id={`${shape}-clip`} clipPathUnits="objectBoundingBox">
          <use href={`#${shape}`} transform="scale(.03125)" />
        </clipPath>
      </svg>
    </span>;
}, (previous, next) => previous.spaceId === next.spaceId);
