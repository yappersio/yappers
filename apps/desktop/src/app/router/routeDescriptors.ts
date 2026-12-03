import {
  backedRouteKind,
  backedRoutePath,
  type BackedRouteKind,
} from "../targets/backedTargetRegistry";

export const productRoutePaths = {
  home: backedRoutePath("home"),
  people: backedRoutePath("people"),
  messages: backedRoutePath("messages"),
  workspaces: backedRoutePath("workspaces"),
  spaces: backedRoutePath("spaces"),
  devices: backedRoutePath("devices"),
  activity: backedRoutePath("activity"),
  settings: backedRoutePath("settings"),
} as const;

export type BackedProductRoute = { kind: BackedRouteKind };

/** The settings sections, in the navigator's order (design-system 10.12.1). */
export const productSettingsSections = [
  "profile",
  "accounts",
  "privacy",
  "activity",
  "appearance",
  "language",
  "chat",
  "voice",
  "stickers",
  "bots",
  "workspaces",
  "notifications",
  "mailbox",
  "contribution",
  "storage",
  "network",
  "devices",
  "diagnostics",
  "help",
  "about",
] as const;
export type ProductSettingsSection =
  (typeof productSettingsSections)[number];

export interface ProductLocationState {
  accountId: string;
  /** Settings' navigator opened this route, which then offers the way back to it (F20). */
  fromSettings?: true;
}

export function buildProductRoute(route: BackedProductRoute): string {
  switch (route.kind) {
    case "home":
      return productRoutePaths.home;
    case "people":
      return productRoutePaths.people;
    case "messages":
      return productRoutePaths.messages;
    case "workspaces":
      return productRoutePaths.workspaces;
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

/** A group chat's page (a group is a Space whose one channel is its chat). */
export function buildGroupRoute(groupId: string): string {
  return `${productRoutePaths.messages}/groups/${encodeURIComponent(groupId)}`;
}

export function buildWorkspaceRoute(workspaceId?: string): string {
  return workspaceId ? `${productRoutePaths.workspaces}/${encodeURIComponent(workspaceId)}` : productRoutePaths.workspaces;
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

/** A section's route; Devices is the device manager itself, with no settings page before it (F20). */
export function buildSettingsRoute(
  section: ProductSettingsSection | null,
): string {
  if (section === "devices") return productRoutePaths.devices;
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

/** The state Settings' navigator opens a route with. */
export function settingsLocationState(accountId: string): ProductLocationState {
  return { accountId, fromSettings: true };
}

export function openedFromSettings(state: unknown): boolean {
  return typeof state === "object" && state !== null && "fromSettings" in state && state.fromSettings === true;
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
