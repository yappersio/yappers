import { useEffect, useMemo } from "react";
import { useStore } from "zustand";
import { scopedSpaceQueryStore } from "../../../../features/scopedSpaces/scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY } from "../../../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { useSpaceIconUrl } from "../../../../features/scopedSpaces/spaceImages";
import { flattenDock } from "../../../../state/layout/dockOrder";
import { useUiLayoutStore } from "../../../../state/layout/uiLayoutStore";
import { spaceArtStore } from "../../../../state/appearance/spaceArtStore";
import { catalogThumbnail } from "../../../ui/art/catalogImages";
import { LOOK_DEFAULT_IMAGE } from "../../../ui/art/catalogModel";
import type { DecorSlotProps } from "../../../theme/decorSlots";
import { PlanetAtlas } from "../art/planets";

let scope: string | null = null, readers = 0;
let layout: { key: string; marks: ReturnType<PlanetAtlas["dock"]> } | null = null;
const atlas = new PlanetAtlas();

export function SpaceMark({ spaceId }: DecorSlotProps["SpaceMark"]) {
  const accountId = useStore(scopedSpaceQueryStore, state => state.accountId);
  const list = useStore(scopedSpaceQueryStore, state => state.entries[SCOPED_SPACE_LIST_KEY]);
  const dock = useUiLayoutStore(state => state.document?.dock ?? null);
  const members = list?.kind === "spaceList" ? [...list.spaces, ...list.syncing]
    .map(space => space.spaceId) : [spaceId];
  const order = dock ? flattenDock(dock).flatMap(ref =>
    ref.kind === "space" && members.includes(ref.spaceId) ? [ref.spaceId] : []) : [];
  const key = [...new Set([...order, ...members, spaceId])].join(",");
  const marks = useMemo(() => {
    if (scope !== accountId) { atlas.clear(); scope = accountId; layout = null; }
    if (layout?.key !== key) layout = { key, marks: atlas.dock(key.split(",")) };
    return layout.marks;
  }, [accountId, key]);
  useEffect(() => {
    readers++;
    return () => { if (--readers === 0) { atlas.clear(); scope = null; layout = null; } };
  }, []);
  const chosen = useStore(spaceArtStore, state => state.entries[spaceId]);
  const picture = useSpaceIconUrl(spaceId) ?? (chosen &&
    chosen.id !== LOOK_DEFAULT_IMAGE["terminal-dark"] ? catalogThumbnail(chosen.id) : null);
  return picture ? <img className="terminal-space-mark" src={picture} alt="" draggable={false} /> :
    <svg className="terminal-space-mark" viewBox="0 0 32 32" shapeRendering="crispEdges"
      aria-hidden="true"><path fill="currentColor" d={marks.get(spaceId)!.path} /></svg>;
}
