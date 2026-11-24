import { previewIds } from "../../e2e/preview/index.mjs";
import { createWorkspaceDocument, workspaceStorageKey } from "../features/workspaces/state/persistence";
import { applyPreset, chain } from "../features/workspaces/model/tree";
import type { ConversationSource, WorkspaceSource } from "../features/workspaces/model/types";
import { accountStorage } from "../shared/storage/scopedStorage";
import type { Locale } from "../i18n/locale";

/** Explicit fixture routes only. Normal app sessions never import this module. */
export function seedWorkspacePreview(scenario: string | null, locale: Locale) {
  if (["workspaces-custom-search", "workspaces-dock-many", "desktop-dock-hover"].includes(scenario ?? "")) scenario = "workspaces-three";
  if (!["workspaces-one", "workspaces-two", "workspaces-three", "workspaces-six-channels", "workspaces-appearance", "workspaces-voice", "call-media-canvas", "call-media-canvas-compact", "call-media-canvas-shown-elsewhere"].includes(scenario ?? "")) return;
  const document = createWorkspaceDocument(locale);
  const workspace = document.workspaces[document.order[0]];
  workspace.name = "Night shift";
  const channel = (space: string, name: string): ConversationSource => ({ kind: "channel", spaceId: previewIds.space(space), channelId: previewIds.channel(space, name) });
  const voice = (name: string): WorkspaceSource => ({ kind: "voice", spaceId: previewIds.space("tokyo"), channelId: previewIds.channel("tokyo", name) });
  // The chat appearance (#77): a channel beside Kenji's DM, whose messages carry a picture and files.
  const sources: WorkspaceSource[] = scenario === "call-media-canvas-shown-elsewhere"
    ? [{
        kind: "share",
        spaceId: previewIds.space("tokyo"),
        channelId: previewIds.channel("tokyo", "lounge"),
      }, channel("tokyo", "general"), voice("lounge")]
    : scenario === "workspaces-six-channels"
    ? [channel("tokyo", "general"), channel("tokyo", "trip-planning"), channel("istanbul", "genel"), channel("hub-dev", "dev"), channel("hub-dev", "releases"), channel("night-owls", "late-night")]
    : scenario === "workspaces-appearance"
      ? [channel("tokyo", "general"), { kind: "dm", peerId: previewIds.account("kenji") }]
      : scenario === "workspaces-voice"
        ? [voice("lounge"), voice("study-room"), { kind: "pins", source: channel("tokyo", "trip-planning") }, { kind: "files", source: { kind: "dm", peerId: previewIds.account("aiko") } }]
        : [channel("tokyo", "general"), { kind: "dm", peerId: previewIds.account("aiko") }, voice("lounge")];
  const count = scenario === "workspaces-one" ? 1 : scenario === "workspaces-two" ? 2 : sources.length;
  sources.slice(0, count).forEach((source, index) => { const id = `window-${index + 1}`; workspace.windows[id] = { id, source }; });
  workspace.focusedId = "window-1";
  workspace.root = chain(Object.keys(workspace.windows), "x");
  document.workspaces[workspace.id] = applyPreset(workspace, scenario === "workspaces-three" ? "master" : "balanced");
  accountStorage.setItem(workspaceStorageKey(previewIds.localAccountId), JSON.stringify(document));
}
