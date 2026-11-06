// What the shell lends the hidden "/perf-diags" tour (`perfTour.ts`): its router, its Space travel,
// and its side panel (the desktop's context column, the phone's drawer). Mounted inside each shell
// frame, under the providers those come from; it renders nothing.

import { useEffect, useRef } from "react";
import { useLocation, useNavigate } from "react-router";

import { productLocationState } from "../../app/router/routeDescriptors";
import { useContextColumn, useShellDrawer } from "../../app/shell/RegionSlots";
import { prefetchSpace, useSpaceTravel } from "../../app/shell/spaceTravel";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { SCOPED_SPACE_LIST_KEY } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import { setPerfTourDriver } from "./perfTour";

/** The phone's drawer belongs to an open channel. */
const MOBILE_DRAWER_ROUTE = /^\/spaces\/[^/]+\/channels\/[^/]+$/u;

function firstSpaceId(): string | null {
  const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
  return list?.kind === "spaceList" ? (list.spaces[0]?.spaceId ?? null) : null;
}

export function PerfTourHost({ accountId }: { accountId: string }) {
  const navigate = useNavigate();
  const location = useLocation();
  const travel = useSpaceTravel();
  const context = useContextColumn();
  const drawer = useShellDrawer();
  const latest = useRef({ navigate, location, travel, context, drawer, accountId });
  latest.current = { navigate, location, travel, context, drawer, accountId };

  useEffect(() => {
    const mobile = isMobileRuntime();
    return setPerfTourDriver({
      mobile,
      location: () => {
        const { pathname, search, state } = latest.current.location;
        return { pathname, search, state: state as unknown };
      },
      go: (path) => void latest.current.navigate(path, { state: productLocationState(latest.current.accountId) }),
      restore: ({ pathname, search, state }) => void latest.current.navigate({ pathname, search }, { state }),
      prepareSpace: () => {
        const spaceId = firstSpaceId();
        if (spaceId !== null) prefetchSpace(spaceId);
      },
      travelToSpace: () => {
        const spaceId = firstSpaceId();
        if (spaceId === null) return false;
        latest.current.travel({ spaceId });
        return true;
      },
      panelShown: () => {
        const { context: column, drawer: sheet, location: here } = latest.current;
        if (mobile) return MOBILE_DRAWER_ROUTE.test(here.pathname) ? sheet.open : null;
        return column.mode === "none" || column.suspended ? null : column.shown;
      },
      setPanel: (open) => {
        const { context: column, drawer: sheet } = latest.current;
        if (mobile) sheet.setOpen(open);
        else if (open) column.reveal();
        else column.hide();
      },
    });
  }, []);

  return null;
}
