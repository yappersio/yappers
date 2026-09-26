// The route the shell reports for a path (design-system 9.2): the root's
// `data-route`, the world's route and the nav column's fallback name. A path
// no route matches is `not-found`, never Home, so no Home decor dresses the
// not-found page and the nav landmark is not announced as Home.

import { parseBackedProductRoute } from "../router/routeDescriptors";
import type { BackedRouteKind } from "../targets/backedTargetRegistry";

/** The route a world shows; `not-found` for a path no route matches (no decor keys on it). */
export type WorldRoute = BackedRouteKind | "not-found";

interface ShellRouteText {
  routes: Readonly<Record<BackedRouteKind, string>>;
  notFound: { title: string };
}

export function shellRouteOf(pathname: string): WorldRoute {
  return parseBackedProductRoute(pathname)?.kind ?? "not-found";
}

/** The nav column's name when no route slot names it. */
export function shellRouteLabel(route: WorldRoute, text: ShellRouteText): string {
  return route === "not-found" ? text.notFound.title : text.routes[route];
}
