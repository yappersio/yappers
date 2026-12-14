export type WorkspaceAxis = "x" | "y";
export type WorkspaceCorner = "nw" | "ne" | "sw" | "se";
export type WorkspaceDockEdge = "left" | "right" | "top" | "bottom";
export type WorkspaceDirection = "auto" | "horizontal" | "vertical" | "left" | "right" | "top" | "bottom";
export type WorkspacePreset = "dwindle" | "master" | "columns" | "balanced";

export interface WorkspaceRect { x: number; y: number; width: number; height: number }
export interface WorkspaceSplit { id: string; axis: WorkspaceAxis; ratio: number; a: WorkspaceNode; b: WorkspaceNode }
export type WorkspaceNode = string | WorkspaceSplit;
export type ConversationSource =
  | { kind: "dm"; peerId: string }
  | { kind: "group"; groupId: string; channelId: string }
  | { kind: "channel"; spaceId: string; channelId: string };
export type WorkspaceSource = ConversationSource
  | { kind: "voice"; spaceId: string; channelId: string }
  | { kind: "stage"; spaceId: string; channelId: string }
  | { kind: "share"; spaceId: string; channelId: string; streamId?: string }
  | { kind: "pins"; source: ConversationSource }
  | { kind: "files"; source: ConversationSource }
  /**
   * A whole Space in one window: its rooms as a tree, the chosen `room` beside it. The room is
   * the window's view, not its identity (`sourceKey`), so choosing another one keeps the window.
   */
  | { kind: "space"; spaceId: string; room?: SpaceRoom };
/** The room a Space window shows: a voice room by its voice view, any other room as a channel. */
export interface SpaceRoom { kind: "channel" | "voice"; channelId: string }
/** Any source but a whole Space: what one room or conversation view renders. */
export type RoomSource = Exclude<WorkspaceSource, { kind: "space" }>;
export interface WorkspaceWindow { id: string; source: WorkspaceSource; title?: string }
export interface WorkspaceArrangement {
  root: WorkspaceNode | null;
  floating: Record<string, WorkspaceRect>;
  mode: "dwindle" | "master";
}
export interface Workspace extends WorkspaceArrangement {
  id: string;
  name: string;
  windows: Record<string, WorkspaceWindow>;
  focusedId: string | null;
  gaps: boolean;
  /** The Canvas page's left column folded by this account on this Canvas (#206). */
  navCollapsed?: boolean;
  promoted?: { id: string; previous: WorkspaceArrangement };
}
export interface WorkspaceTemplate { id: string; name: string; workspace: Workspace }
export interface WorkspaceDocument {
  version: 1;
  activeWorkspaceId: string;
  order: string[];
  workspaces: Record<string, Workspace>;
  templates: WorkspaceTemplate[];
}
export interface SplitGeometry {
  id: string;
  axis: WorkspaceAxis;
  rect: WorkspaceRect;
  /** Available length after the gap. */
  span: number;
  cut: number;
  min: number;
  max: number;
  ratio: number;
}
export interface WorkspaceProjection {
  rects: Map<string, WorkspaceRect>;
  splits: SplitGeometry[];
  parked: string[];
  visible: string[];
}
export interface InsertWindowOptions {
  direction?: WorkspaceDirection;
  anchorId?: string | null;
  bounds?: WorkspaceRect;
  gap?: number;
}
export interface AddWindowOptions extends InsertWindowOptions {
  workspaceId?: string;
  title?: string;
  /** Place a newly admitted source at the stage edge in the same transaction. */
  dockEdge?: WorkspaceDockEdge;
}

/** A new account starts with this many canvases; one can be added up to the cap, or deleted down to one (#111). */
export const DEFAULT_WORKSPACES = 10;
export const MAX_WORKSPACES = 30;
export const MAX_WORKSPACE_WINDOWS = 12;
export const MAX_WORKSPACE_TEMPLATES = 20;
export const WORKSPACE_MIN_WIDTH = 240;
export const WORKSPACE_MIN_HEIGHT = 160;
/** Preferences guide automatic insertion, never prevent an explicit smaller resize. */
export const WORKSPACE_PREFERRED_WIDTH = 280;
export const WORKSPACE_PREFERRED_HEIGHT = 220;

/** View type is part of the identity; a conversation and its Pins may coexist. */
export function sourceKey(source: WorkspaceSource): string {
  switch (source.kind) {
    case "dm": return `dm:${source.peerId}`;
    case "group": return `group:${source.groupId}:${source.channelId}`;
    case "channel": case "voice": case "stage": return `${source.kind}:${source.spaceId}:${source.channelId}`;
    case "share": return `share:${source.spaceId}:${source.channelId}:${source.streamId ?? ""}`;
    case "pins": case "files": return `${source.kind}:${sourceKey(source.source)}`;
    case "space": return `space:${source.spaceId}`;
  }
}

/** What a window of `source` shows now: a Space window's chosen room, `null` before one is chosen. */
export function shownSource(source: WorkspaceSource): RoomSource | null {
  if (source.kind !== "space") return source;
  return source.room === undefined ? null : { kind: source.room.kind, spaceId: source.spaceId, channelId: source.room.channelId };
}
