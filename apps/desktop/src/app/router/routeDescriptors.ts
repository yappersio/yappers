import {
  backedRouteKind,
  backedRoutePath,
  type BackedRouteKind,
} from "../targets/backedTargetRegistry";

export const productRoutePaths = {
  home: backedRoutePath("home"),
  people: backedRoutePath("people"),
  devices: backedRoutePath("devices"),
  activity: backedRoutePath("activity"),
  settings: backedRoutePath("settings"),
} as const;

export type BackedProductRoute = { kind: BackedRouteKind };

export interface ProductLocationState {
  accountId: string;
}

export function buildProductRoute(route: BackedProductRoute): string {
  switch (route.kind) {
    case "home":
      return productRoutePaths.home;
    case "people":
      return productRoutePaths.people;
    case "devices":
      return productRoutePaths.devices;
    case "activity":
      return productRoutePaths.activity;
    case "settings":
      return productRoutePaths.settings;
  }
}

export function parseBackedProductRoute(
  pathname: string,
): BackedProductRoute | null {
  const kind = backedRouteKind(pathname);
  return kind === null ? null : { kind };
}

export function productLocationState(accountId: string): ProductLocationState {
  return { accountId };
}

export function readProductLocationAccount(
  state: unknown,
): string | null {
  if (
    typeof state !== "object" ||
    state === null ||
    !("accountId" in state) ||
    typeof state.accountId !== "string"
  ) {
    return null;
  }
  return state.accountId;
}
