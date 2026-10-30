import { createContext, memo, useContext, useLayoutEffect, useSyncExternalStore } from "react";
import { useStore } from "zustand";
import { scopedSpaceQueryStore } from "../../../../features/scopedSpaces/scopedSpaceQueryStore";
import { useSpaceIconUrl } from "../../../../features/scopedSpaces/spaceImages";
import { spaceArtStore } from "../../../../state/appearance/spaceArtStore";
import { catalogThumbnail } from "../../../ui/art/catalogImages";
import { LOOK_DEFAULT_IMAGE } from "../../../ui/art/catalogModel";
import type { DecorSlotProps } from "../../../theme/decorSlots";
import { SpacePlanetCache } from "../art/planets";

const cache = new SpacePlanetCache();
const DockAccount = createContext<string | undefined>(undefined);

export function SpaceMarks({ accountId, ids, children }: DecorSlotProps["SpaceMarks"]) {
  useLayoutEffect(() => cache.prepare(accountId, ids), [accountId, ids]);
  return <DockAccount.Provider value={accountId}>{children}</DockAccount.Provider>;
}

export const SpaceMark = memo(function SpaceMark({ spaceId }: DecorSlotProps["SpaceMark"]) {
  const batch = useContext(DockAccount);
  const reader = useStore(scopedSpaceQueryStore, state => state.accountId);
  const account = batch ?? reader;
  const mark = useSyncExternalStore(cache.subscribe,
    () => cache.read(account, spaceId), () => undefined);
  useLayoutEffect(() => {
    if (batch === undefined) cache.ensure(account, spaceId);
  }, [account, batch, spaceId]);
  const chosen = useStore(spaceArtStore, state => state.entries[spaceId]);
  const picture = useSpaceIconUrl(spaceId) ?? (chosen &&
    chosen.id !== LOOK_DEFAULT_IMAGE["terminal-dark"] ? catalogThumbnail(chosen.id) : null);
  return picture ? <img className="terminal-space-mark" src={picture} alt="" draggable={false} /> :
    <svg className="terminal-space-mark" viewBox="0 0 32 32" shapeRendering="crispEdges"
      aria-hidden="true"><path fill="currentColor" d={mark?.path} /></svg>;
});
