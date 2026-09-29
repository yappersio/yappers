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

export type BackedProductRoute = { kind: BackedRouteKind };

/**
 * The settings sections, in the navigator's order (design-system 10.12.1).
 * The removed `general` and `desktop` sections redirect (owner decision D13):
 * see `settingsRedirects`.
 */
export const productSettingsSections = [
  "profile",
  "privacy",
  "appearance",
  "language",
  "voice",
  "notifications",
  "mailbox",
  "contribution",
  "network",
  "devices",
  "about",
] as const;
export type ProductSettingsSection =
  (typeof productSettingsSections)[number];

/** Retired settings sections and the section each now leads to (owner decision D13). */
export const settingsRedirects = {
  general: "appearance",
  desktop: "about",
} as const satisfies Record<string, ProductSettingsSection>;

export type RetiredSettingsSection = keyof typeof settingsRedirects;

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
