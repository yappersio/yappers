import {
  backedRouteKind,
  backedRoutePath,
  type BackedRouteKind,
} from "../targets/backedTargetRegistry";

export const productRoutePaths = {
  home: backedRoutePath("home"),
  people: backedRoutePath("people"),
  messages: backedRoutePath("messages"),
  spaces: backedRoutePath("spaces"),
  devices: backedRoutePath("devices"),
  activity: backedRoutePath("activity"),
  settings: backedRoutePath("settings"),
} as const;

/**
 * The scoped-protocol (ADR 0055) Space route family, registered beside the
 * legacy `productRoutePaths.spaces` family (plan slice S7b2b). Deliberately
 * not part of `backedRouteTargets`/`BackedProductRoute`: that closed union
 * drives deep-link intent classification and Dock eligibility for the
 * legacy top-level product destinations, neither of which this slice wires
 * up yet, and extending it would ripple into every exhaustive switch over
 * `BackedRouteKind` for no behavior this slice needs.
 */
export const scopedSpacesRoutePaths = {
  root: "/scoped-spaces",
} as const;

export type BackedProductRoute = { kind: BackedRouteKind };

export const productSettingsSections = [
  "general",
  "profile",
  "appearance",
  "privacy",
  "contribution",
  "desktop",
  "devices",
  "about",
] as const;
export type ProductSettingsSection =
  (typeof productSettingsSections)[number];

export interface ProductLocationState {
  accountId: string;
}

export function buildProductRoute(route: BackedProductRoute): string {
  switch (route.kind) {
    case "home":
      return productRoutePaths.home;
    case "people":
      return productRoutePaths.people;
    case "messages":
      return productRoutePaths.messages;
    case "spaces":
      return productRoutePaths.spaces;
    case "devices":
      return productRoutePaths.devices;
    case "activity":
      return productRoutePaths.activity;
    case "settings":
      return productRoutePaths.settings;
  }
}

export function buildConversationRoute(peerAccountId: string): string {
  return buildMessagesClassicRoute(peerAccountId);
}

export function buildMessagesClassicRoute(
  peerAccountId: string | null,
): string {
  return peerAccountId === null
    ? `${productRoutePaths.messages}/classic`
    : `${productRoutePaths.messages}/classic/${encodeURIComponent(peerAccountId)}`;
}

export function buildMessagesCanvasRoute(canvasId: string): string {
  return `${productRoutePaths.messages}/canvases/${encodeURIComponent(canvasId)}`;
}

export function buildSpaceRoute(spaceId: string): string {
  return `${productRoutePaths.spaces}/${encodeURIComponent(spaceId)}`;
}

export function buildSpaceChannelRoute(
  spaceId: string,
  channelId: string,
): string {
  return `${buildSpaceRoute(spaceId)}/channels/${encodeURIComponent(channelId)}`;
}

export function buildScopedSpaceRoute(spaceId: string): string {
  return `${scopedSpacesRoutePaths.root}/${encodeURIComponent(spaceId)}`;
}

export function buildScopedSpaceChannelRoute(
  spaceId: string,
  channelId: string,
): string {
  return `${buildScopedSpaceRoute(spaceId)}/channels/${encodeURIComponent(channelId)}`;
}

export function buildSettingsRoute(
  section: ProductSettingsSection | null,
): string {
  return section === null
    ? productRoutePaths.settings
    : `${productRoutePaths.settings}/${encodeURIComponent(section)}`;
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
