import { buildSpaceRoute, productRoutePaths } from "../../app/router/routeDescriptors";
import type { CallScope } from "./callPeopleModel";

/**
 * Where the desktop's call strip shows (test 0.0.1 #15a, #140): on Home, where it is the way back
 * to the call. Never in the call's own place -- the direct conversation of a DM call, or the Space
 * (or group chat) that holds the voice channel: the place shows the call's own row
 * (`CallPlaceBar`) over its stage, or the voice bar in the nav footer leads to it. Every other page
 * reaches the call through that voice bar, so the strip is not repeated there -- unless a route
 * folded that column away (`navHidden`), when the strip is the call's only way back. A canvas
 * window that shows the call's own room (`ownWindowVisible`) is its home there, so the strip
 * steps aside (#30).
 */
export function callStripShown(
  pathname: string,
  call: { target: string; scope: CallScope },
  navHidden: boolean,
  ownWindowVisible = false,
): boolean {
  if (ownWindowVisible || inCallPlace(pathname, call)) return false;
  return navHidden || pathname === productRoutePaths.home;
}

/** Whether `pathname` is the call's own place: its conversation, its Space or its group chat. */
function inCallPlace(pathname: string, call: { target: string; scope: CallScope }): boolean {
  if (pathname === call.target) return true;
  if (call.scope.kind !== "scoped") return false;
  const space = buildSpaceRoute(call.scope.spaceId);
  const group = `${productRoutePaths.messages}/groups/${encodeURIComponent(call.scope.spaceId)}`;
  return [space, group].some(place => pathname === place || pathname.startsWith(`${place}/`));
}
