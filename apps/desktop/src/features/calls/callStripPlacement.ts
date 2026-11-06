import { buildSpaceRoute, productRoutePaths } from "../../app/router/routeDescriptors";
import type { CallScope } from "./callPeopleModel";

/**
 * Where the desktop's call strip shows (one-home rule, test 0.0.1 #15a): on Home and in the
 * call's own place -- the Space (or group chat) that holds the voice channel, or the direct
 * conversation of a DM call. Every other page reaches the call through the voice bar in the
 * nav footer, so the strip is not repeated there -- unless a route folded that column away
 * (`navHidden`), when the strip is the call's only way back. A canvas window that shows the
 * call's own room (`ownWindowVisible`) is its home there, so the strip steps aside (#30). An
 * expanded strip always stays, so the stage it opened can still be collapsed.
 */
export function callStripShown(
  pathname: string,
  call: { target: string; scope: CallScope; expanded: boolean },
  navHidden: boolean,
  ownWindowVisible = false,
): boolean {
  if (call.expanded) return true;
  if (ownWindowVisible) return false;
  if (navHidden || pathname === productRoutePaths.home) return true;
  if (pathname === call.target) return true;
  if (call.scope.kind !== "scoped") return false;
  const space = buildSpaceRoute(call.scope.spaceId);
  const group = `${productRoutePaths.messages}/groups/${encodeURIComponent(call.scope.spaceId)}`;
  return [space, group].some(place => pathname === place || pathname.startsWith(`${place}/`));
}
