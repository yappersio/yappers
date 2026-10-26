import { previewIds } from "../../e2e/preview/index.mjs";
import { createWorkspaceDocument, workspaceStorageKey } from "../features/workspaces/state/persistence";
import { applyPreset, chain } from "../features/workspaces/model/tree";
import type { WorkspaceSource } from "../features/workspaces/model/types";

/** Explicit fixture routes only. Normal app sessions never import this module. */
export function seedWorkspacePreview(scenario: string | null, locale: "en" | "tr") {
  if (scenario === "workspaces-custom-search") scenario = "workspaces-three";
  if (scenario !== "workspaces-three" && scenario !== "workspaces-six-channels") return;
  const document = createWorkspaceDocument(locale);
  const workspace = document.workspaces[document.order[0]];
  workspace.name = "Night shift";
  const channel = (space: string, name: string): WorkspaceSource => ({ kind: "channel", spaceId: previewIds.space(space), channelId: previewIds.channel(space, name) });
  const sources: WorkspaceSource[] = scenario === "workspaces-three"
    ? [channel("tokyo", "general"), { kind: "dm", peerId: previewIds.account("aiko") }, { kind: "voice", spaceId: previewIds.space("tokyo"), channelId: previewIds.channel("tokyo", "lounge") }]
    : [channel("tokyo", "general"), channel("tokyo", "trip-planning"), channel("istanbul", "genel"), channel("hub-dev", "dev"), channel("hub-dev", "releases"), channel("night-owls", "late-night")];
  sources.forEach((source, index) => { const id = `window-${index + 1}`; workspace.windows[id] = { id, source }; });
  workspace.focusedId = "window-1";
  workspace.root = chain(Object.keys(workspace.windows), "x");
  document.workspaces[workspace.id] = applyPreset(workspace, scenario === "workspaces-three" ? "master" : "balanced");
  window.localStorage.setItem(workspaceStorageKey(previewIds.localAccountId), JSON.stringify(document));
}
