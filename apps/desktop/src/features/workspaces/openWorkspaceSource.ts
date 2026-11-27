import type { NavigateFunction } from "react-router";
import type { CommandIntent } from "../../app/command/types";
import { buildWorkspaceRoute, productLocationState } from "../../app/router/routeDescriptors";
import { enCatalog } from "../../i18n/catalogs/en";
import { loadedCatalog } from "../../i18n/catalogs/loadCatalog";
import type { Locale } from "../../i18n/types";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { toast } from "../../shared/ui/overlay/toast";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { parseSource } from "./state/persistence";
import { workspaceStore } from "./state/workspaceStore";
import type { WorkspaceSource } from "./model/types";

const workspaceText = (locale: Locale = "en") => (loadedCatalog(locale) ?? enCatalog).workspaces;
export const openWorkspaceLabel = (locale: Locale = "en") => workspaceText(locale).openInCanvas;
export interface OpenWorkspaceSourceRequest {
  accountId: string;
  source: WorkspaceSource;
  title?: string;
  locale?: Locale;
}
export type OpenWorkspaceSourceResult = { status: "opened"; workspaceId: string; windowId: string }
  | { status: "mobile" | "unavailable" | "full" };
export interface OpenWorkspaceSourceDependencies {
  mobile(): boolean;
  currentAccountId(): string | null;
  hydrate(accountId: string, locale: Locale): void;
  addWindow(source: WorkspaceSource, options: { title?: string }): string | null;
  activeWorkspaceId(): string;
  navigate(path: string, options: { state: { accountId: string } }): unknown;
}

/** Explicit view handoff only: opening a voice source never invokes a join action. */
export function executeOpenWorkspaceSource(request: OpenWorkspaceSourceRequest, dependencies: OpenWorkspaceSourceDependencies): OpenWorkspaceSourceResult {
  if (dependencies.mobile()) return { status: "mobile" };
  if (!request.accountId || dependencies.currentAccountId() !== request.accountId) return { status: "unavailable" };
  const source = parseSource(request.source);
  if (!source) return { status: "unavailable" };
  dependencies.hydrate(request.accountId, request.locale ?? "en");
  const windowId = dependencies.addWindow(source, request.title === undefined ? {} : { title: request.title });
  if (windowId === null) return { status: "full" };
  const workspaceId = dependencies.activeWorkspaceId();
  dependencies.navigate(buildWorkspaceRoute(workspaceId), { state: productLocationState(request.accountId) });
  return { status: "opened", workspaceId, windowId };
}

export function openWorkspaceSource(request: OpenWorkspaceSourceRequest & { navigate: NavigateFunction }): OpenWorkspaceSourceResult {
  const result = executeOpenWorkspaceSource(request, {
    mobile: isMobileRuntime,
    currentAccountId: () => {
      const state = canonicalStore.getState().loadState;
      return state.kind === "ready" && state.snapshot.account.state === "ready" ? state.snapshot.account.accountId : null;
    },
    hydrate: workspaceStore.hydrate,
    addWindow: (source, options) => workspaceStore.addWindow(source, options),
    activeWorkspaceId: () => workspaceStore.getSnapshot().document.activeWorkspaceId,
    navigate: request.navigate,
  });
  if (result.status === "full") toast.show({ owner: "workspace-open", tone: "warning", title: workspaceText(request.locale).full });
  return result;
}

/**
 * Metadata changes the view kind, not the action: no command is executed here.
 * An app room is reserved for a later build (the Space scene says what it
 * needs instead of rendering the mini app), so it opens no canvas source.
 */
export function workspaceSourceFromCommand(intent: CommandIntent, channelType?: "text" | "voice" | "app" | "forum"): WorkspaceSource | null {
  if (intent.kind === "open-person" || intent.kind === "open-message") return { kind: "dm", peerId: intent.accountId };
  if (intent.kind === "join-voice") return { kind: "voice", spaceId: intent.spaceId, channelId: intent.channelId };
  if (intent.kind === "open-channel") {
    if (channelType === "app" || channelType === "forum") return null;
    return { kind: channelType === "voice" ? "voice" : "channel", spaceId: intent.spaceId, channelId: intent.channelId };
  }
  return null;
}
