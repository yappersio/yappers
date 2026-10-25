// The conversation the focused Workspace window shows (desktop). No route names it on
// `/workspaces`, so the Workspace publishes its focused, visible window here while it is mounted, and
// `openConversationOf` reads it: a notification for that conversation is as redundant as one for a
// routed conversation (plan slice T5). Calls, shares, pins and files windows show no timeline, so
// they name nothing.

import { useEffect } from "react";

import type { WorkspaceSource } from "../../features/workspaces/model/types";
import type { OpenConversation } from "./openConversation";

let published: OpenConversation | null = null;

/** The conversation a Workspace window showing `source` reads, or `null`. */
export function workspaceOpenConversation(source: WorkspaceSource | null): OpenConversation | null {
  if (source === null) return null;
  switch (source.kind) {
    case "dm":
      return { kind: "direct", peerAccountId: source.peerId };
    case "group":
      return { kind: "channel", spaceId: source.groupId, channelId: source.channelId };
    case "channel":
      return { kind: "channel", spaceId: source.spaceId, channelId: source.channelId };
    default:
      return null;
  }
}

/** Publishes `open` as the focused Workspace conversation; the cleanup withdraws only this one. */
export function publishWorkspaceConversation(open: OpenConversation | null): () => void {
  published = open;
  return () => {
    if (published === open) published = null;
  };
}

/** The focused Workspace conversation, while the Workspace shows one. */
export function workspaceConversation(): OpenConversation | null {
  return published;
}

/** Keeps the published conversation in step with the focused, visible Workspace window's `source`. */
export function usePublishWorkspaceConversation(source: WorkspaceSource | null): void {
  const open = workspaceOpenConversation(source);
  const key = open === null ? "" : JSON.stringify(open);
  useEffect(
    () => (key === "" ? undefined : publishWorkspaceConversation(JSON.parse(key) as OpenConversation)),
    [key],
  );
}
