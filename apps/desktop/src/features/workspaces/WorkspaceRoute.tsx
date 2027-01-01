import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type MouseEvent } from "react";
import { createPortal } from "react-dom";
import { useNavigate, useParams } from "react-router";
import { ArrowLeftRight, Columns3, Grid2X2, Keyboard, MoreHorizontal, Paintbrush, PanelLeftClose, PanelLeftOpen, PanelTop, Plus, Save, Search, Trash2, X } from "lucide-react";
import { NavSlot, ContextSlot, useCollapseNavColumn, useContextColumn } from "../../app/shell/RegionSlots";
import { usePublishWorkspaceConversation } from "../../app/notifications/workspaceConversation";
import { usePublishVisibleVoiceWindows } from "./state/visibleVoiceWindows";
import { useColumnDrawer } from "./view/useColumnDrawer";
import { useCanvasStrip } from "./view/useCanvasStrip";
import { useAppearance } from "../../shared/theme/useAppearance";
import { buildWorkspaceRoute, productLocationState } from "../../app/router/routeDescriptors";
import type { AppSnapshot, ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { HubContextMenuLayer, HubMenu, type HubMenuEntry } from "../../shared/ui/primitive/HubMenu";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubPromptDialog } from "../../shared/ui/overlay/HubPromptDialog";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { toast } from "../../shared/ui/overlay/toast";
import { useUiLayoutStore } from "../../state/layout/uiLayoutStore";
import { MessagesAppearanceInspector, allocateAppearanceSessionId } from "../messages/appearance/MessagesAppearanceInspector";
import { alignedWidthBoundary, applyPreset, cornerBoundaries, dockWindow, insertWindow, layoutGap, promoteWindow, resizeCorner, resizeSplit, restorePromotion, swapWindows, toggleFloating } from "./model/tree";
import { MAX_WORKSPACES, MAX_WORKSPACE_WINDOWS, WORKSPACE_MIN_HEIGHT, WORKSPACE_MIN_WIDTH, shownSource, sourceKey, type SpaceRoom, type SplitGeometry, type Workspace, type WorkspaceCorner, type WorkspaceDirection, type WorkspaceDockEdge, type WorkspaceRect, type WorkspaceSource, type ConversationSource } from "./model/types";
import type { MessagesAppearanceTarget } from "../../state/layout/appearanceSchema";
import { workspaceStore, useWorkspaceState } from "./state/workspaceStore";
import { useWorkspaceShortcuts } from "./shortcuts/useWorkspaceShortcuts";
import type { WorkspaceCommand } from "./shortcuts/commands";
import { useWorkspaceCatalogue } from "./sources/catalogue";
import { WorkspaceSourceInspector } from "./sources/WorkspaceSourceTools";
import { lockableChat } from "./sources/sourceModel";
import { useChatLockHides } from "../chatLock/chatLockStore";
import { useWorkspaceOnScreen } from "./sources/WorkspaceSourceContent";
import { useWorkspaceGestures } from "./input/useWorkspaceGestures";
import { useActiveCallOwner } from "../calls/useCallMedia";
import { heldCallOwner } from "../calls/activeCallOwner";
import { WorkspaceCallPanel } from "./view/WorkspaceCallPanel";
import { PhoneCall } from "lucide-react";
import {
  callLayout,
  hideCanvasCallPanel,
  setCanvasCallPanelActive,
  showCanvasCallPanel,
  useCanvasCallPanel,
} from "./state/canvasCallPanel";
import { animateWorkspaceClose, snapWorkspaceRect } from "./motion/rectMotion";
import { useWorkspaceRectMotion } from "./motion/useWorkspaceRectMotion";
import { isWorkspaceEditingTarget, neighboringWindow } from "./input/interactionModel";
import { isWorkspaceOwnerCurrent, type WorkspaceOperationOwner as OperationOwner } from "./input/ownerScope";
import { WorkspaceWindow, workspaceSourceIcon } from "./view/WorkspaceWindow";
import { WorkspaceDropGuide } from "./view/WorkspaceDropGuide";
import { workspaceEdges } from "./view/workspaceSeams";
import "../../styles/features/workspaces.css";
import "../../styles/features/workspace-drop-guide.css";

interface Props { accountId: string; contacts: ContactSnapshot[]; canonicalRevision: number; onSnapshot(snapshot: AppSnapshot): void }
interface MenuSession { id?: string; split?: string; position: { x: number; y: number }; anchor: HTMLElement | null }
interface FormSession { kind: "rename" | "save"; anchor: HTMLElement | null; owner: OperationOwner }

export function WorkspaceRoute(props: Props) {
  const { locale, messages } = useI18n();
  const text = messages.workspaces;
  const state = useWorkspaceState();
  const workspace = state.document.workspaces[state.document.activeWorkspaceId];
  const hasWindows = Object.keys(workspace.windows).length > 0;
  // One call at a time: the panel follows the held call owner and is not part of the saved layout.
  const callOwner = heldCallOwner(useActiveCallOwner());
  const callKey = callOwner === null ? null
    : callOwner.kind === "dm" ? `dm:${callOwner.call.callId}` : `voice:${callOwner.channel.joinId}`;
  const callPanel = useCanvasCallPanel();
  // The left column folds away for more room (#19, #110, #206); the choice belongs to this
  // Canvas in the account's layout document, and a Canvas with no panels never folds.
  const column = useColumnDrawer(workspace);
  const navCollapsed = column.collapsed;
  useCollapseNavColumn(navCollapsed && !isMobileRuntime());
  // Slots are reused across accounts. A deferred action owns this exact route visit,
  // not merely a workspace string that may exist again after a switch away and back.
  const mounted = useRef(true);
  const renderedAccount = useRef(props.accountId); renderedAccount.current = props.accountId;
  const ownerRef = useRef<OperationOwner>({ accountId: props.accountId, workspaceId: workspace.id, generation: 0 });
  if (ownerRef.current.accountId !== props.accountId || ownerRef.current.workspaceId !== workspace.id) {
    ownerRef.current = { accountId: props.accountId, workspaceId: workspace.id, generation: ownerRef.current.generation + 1 };
  }
  const owner = ownerRef.current;
  const isCurrentOwner = useCallback((candidate: OperationOwner) => {
    const live = workspaceStore.getSnapshot();
    return isWorkspaceOwnerCurrent(candidate, ownerRef.current, mounted.current, {
      accountId: live.accountId, hydrated: live.hydrated, activeWorkspaceId: live.document.activeWorkspaceId,
      workspaceExists: live.document.workspaces[candidate.workspaceId] !== undefined,
    });
  }, []);
  useLayoutEffect(() => {
    mounted.current = true;
    let previousAccount = workspaceStore.getSnapshot().accountId;
    let previousWorkspace = workspaceStore.getSnapshot().document.activeWorkspaceId;
    const unsubscribe = workspaceStore.subscribe(() => {
      const live = workspaceStore.getSnapshot();
      if (live.accountId === previousAccount && live.document.activeWorkspaceId === previousWorkspace) return;
      previousAccount = live.accountId; previousWorkspace = live.document.activeWorkspaceId;
      // Invalidate even an away-and-back switch batched before a React render.
      // If React already observed this visit, its render has invalidated the old owner.
      if (ownerRef.current.accountId !== live.accountId || ownerRef.current.workspaceId !== previousWorkspace) {
        ownerRef.current = { accountId: renderedAccount.current, workspaceId: previousWorkspace, generation: ownerRef.current.generation + 1 };
      }
    });
    return () => { mounted.current = false; unsubscribe(); };
  }, []);
  const catalogue = useWorkspaceCatalogue(props.accountId, props.contacts);
  const navigate = useNavigate();
  const { workspaceId } = useParams<{ workspaceId?: string }>();
  const confirm = useConfirm();
  const contextColumn = useContextColumn();
  const stage = useRef<HTMLDivElement | null>(null);
  const [stageBounds, setBounds] = useState<WorkspaceRect>({ x: 0, y: 0, width: 1200, height: 800 });
  const [stageMeasured, setStageMeasured] = useState(false);
  const [gap, setGap] = useState(8);
  const showingCall = callOwner !== null && !callPanel.hidden && hasWindows;
  const { rooms: bounds, call: callSlot } = useMemo(() => callLayout(stageBounds, gap, showingCall),
    [stageBounds, gap, showingCall]);
  // The handlers the windows hold read the stage's size here, so a new size (the column folding,
  // a window resize) re-renders no window (#110).
  const geometry = useRef({ bounds, gap }); geometry.current = { bounds, gap };
  const [menu, setMenu] = useState<MenuSession | null>(null);
  const [picker, setPicker] = useState<{ anchor: HTMLElement | null; direction: WorkspaceDirection; anchorId?: string; dockEdge?: WorkspaceDockEdge } | null>(null);
  const [pickerQuery, setPickerQuery] = useState("");
  const [navQuery, setNavQuery] = useState("");
  const [form, setForm] = useState<FormSession | null>(null);
  const formRef = useRef(form); formRef.current = form;
  const [inspector, setInspector] = useState<{ id: string; kind: "members" | "pins" | "files"; trigger: HTMLElement | null } | null>(null);
  // The chat appearance of one conversation (#77): one inspector session per opening.
  const [appearance, setAppearance] = useState<{ windowId: string; sessionId: number; trigger: HTMLElement | null } | null>(null);
  const layoutDocument = useUiLayoutStore(layout => layout.document);
  const appearanceTarget = useMemo<MessagesAppearanceTarget | null>(() => {
    const windowSource = appearance === null ? undefined : workspace.windows[appearance.windowId]?.source;
    // A Space window's chat appearance is its shown room's, as its own window would have it.
    const source = windowSource === undefined ? null : shownSource(windowSource);
    if (source === null) return null;
    if (source.kind !== "dm" && source.kind !== "group" && source.kind !== "channel") return null;
    return { scope: "chat", accountId: props.accountId, chatId: sourceKey(source) };
  }, [appearance, props.accountId, workspace.windows]);
  useEffect(() => {
    if (appearance !== null && appearanceTarget === null) setAppearance(null);
  }, [appearance, appearanceTarget]);
  const [arrange, setArrange] = useState(false);
  const [resizeMode, setResizeMode] = useState(false);
  const [announcement, setAnnouncement] = useState("");
  const nextDirection = useRef<WorkspaceDirection>("auto");
  const origins = useRef<{ workspaceId: string; rects: Map<string, WorkspaceRect> }>({ workspaceId: workspace.id, rects: new Map() });
  const pendingOrigin = useRef<WorkspaceRect | null>(null);
  if (origins.current.workspaceId !== workspace.id) origins.current = { workspaceId: workspace.id, rects: new Map() };
  const activeWorkspace = useRef(workspace); activeWorkspace.current = workspace;
  const ready = state.hydrated && state.accountId === props.accountId && !isMobileRuntime();

  useEffect(() => { workspaceStore.hydrate(props.accountId, locale); }, [props.accountId, locale]);
  useEffect(() => { if (ready && workspaceId && state.document.workspaces[workspaceId]) workspaceStore.selectWorkspace(workspaceId); }, [ready, workspaceId]);
  // The panel belongs to the open Canvas, not to the saved layout: opening a call shows it
  // automatically, switching Canvas opens that Canvas's panel, and ending the call closes it.
  useLayoutEffect(() => {
    if (isMobileRuntime()) return undefined;
    setCanvasCallPanelActive(true);
    return () => setCanvasCallPanelActive(false);
  }, []);
  useEffect(() => {
    if (isMobileRuntime() || !ready) return;
    if (callKey === null) hideCanvasCallPanel();
    else showCanvasCallPanel();
  }, [callKey, ready, workspace.id]);
  useEffect(() => { setMenu(null); setInspector(null); setAppearance(null); setPicker(null); setForm(null); setResizeMode(false); }, [workspace.id]);
  useEffect(() => {
    if (!state.error || !ready) return;
    toast.show({ tone: "warning", title: text.layoutSaveFailed, owner: "workspace", dedupeKey: `workspace-storage:${props.accountId}`, action: { label: messages.common.retry, onAction: () => { if (isCurrentOwner(owner)) workspaceStore.retryWrite(); } } });
  }, [state.error, ready, text.layoutSaveFailed, messages.common.retry, props.accountId, isCurrentOwner, owner]);

  useLayoutEffect(() => {
    const element = stage.current;
    if (!element) return;
    let frame = 0;
    const measure = () => {
      frame = 0;
      const width = element.clientWidth, height = element.clientHeight;
      if (width > 0 && height > 0) {
        setStageMeasured(true);
        setBounds(previous => previous.width === width && previous.height === height ? previous : { x: 0, y: 0, width, height });
      }
      const value = Number.parseFloat(getComputedStyle(element).getPropertyValue("--workspace-gap"));
      if (Number.isFinite(value)) setGap(value);
    };
    const schedule = () => { if (!frame) frame = requestAnimationFrame(measure); };
    const observer = new ResizeObserver(schedule); observer.observe(element);
    const themes = new MutationObserver(schedule); // The look is a class on <html>; watching the whole tree would re-measure on every hover and focus class in the app.
    themes.observe(document.documentElement, { attributes: true, attributeFilter: ["class"] });
    measure();
    return () => { observer.disconnect(); themes.disconnect(); cancelAnimationFrame(frame); };
  }, [ready]);

  const focusWindow = useCallback((id: string, moveFocus = false) => {
    if (!isCurrentOwner(owner)) return;
    const current = activeWorkspace.current;
    if (!current.windows[id]) return;
    if (current.focusedId !== id) workspaceStore.updateWorkspace(current.id, value => value.focusedId === id ? value : ({ ...value, focusedId: id }));
    setInspector(value => { if (!value || value.id === id) return value; const kind = current.windows[id].source.kind; return kind === "dm" && value.kind !== "files" ? null : { ...value, id }; });
    if (moveFocus) requestAnimationFrame(() => { if (isCurrentOwner(owner)) stage.current?.querySelector<HTMLElement>(`[data-workspace-grip="${CSS.escape(id)}"]`)?.focus({ preventScroll: true }); });
  }, [isCurrentOwner, owner]);
  const commit = useCallback((next: Workspace) => { if (isCurrentOwner(owner) && next.id === owner.workspaceId) workspaceStore.updateWorkspace(owner.workspaceId, () => next); }, [isCurrentOwner, owner]);
  const gestures = useWorkspaceGestures({ workspace, bounds, gap, stage, onCommit: commit, onFocus: focusWindow });
  // Each pane's frame and the seams between them share the snapped rectangles, so two neighbours
  // never draw the same edge twice and no stroke lands on a fractional device pixel.
  const snappedRects = new Map([...gestures.projection.rects].map(([id, rect]) => [id, snapWorkspaceRect(rect)] as const));
  const paneEdges = workspaceEdges(snappedRects, new Set(Object.keys(workspace.floating)), layoutGap(workspace.gaps, gap), workspace.focusedId);
  const floatingLayers = useMemo(() => {
    const ids = Object.keys(gestures.presentation.floating).filter(id => id !== workspace.focusedId);
    if (workspace.focusedId && gestures.presentation.floating[workspace.focusedId]) ids.push(workspace.focusedId);
    return new Map(ids.map((id, index) => [id, 30 + index * 3]));
  }, [gestures.presentation.floating, workspace.focusedId]);
  // Focusing a newly added room must never lower an active call.
  const callPanelAboveLayer = useMemo(() => {
    let layer = 82; // Moving windows occupy layers 80 and 81.
    for (const value of floatingLayers.values()) layer = Math.max(layer, value + 3);
    return layer;
  }, [floatingLayers]);
  useWorkspaceRectMotion({ stage, workspaceId: `${props.accountId}:${workspace.id}`, projection: gestures.projection, movingId: gestures.movingId,
    resizing: gestures.resizing, active: gestures.active, origins: origins.current.rects, pendingOrigin: pendingOrigin.current, stageKey: `${bounds.width}x${bounds.height}:${gap}` });
  const focusedWindowSource = ready && workspace.focusedId && gestures.projection.visible.includes(workspace.focusedId) ? workspace.windows[workspace.focusedId]?.source ?? null : null;
  // A Space window stands for the room it shows: on screen, in notifications, as a voice window.
  const focusedSource = focusedWindowSource === null ? null : shownSource(focusedWindowSource);
  useWorkspaceOnScreen(focusedSource);
  usePublishWorkspaceConversation(focusedSource);
  usePublishVisibleVoiceWindows(ready ? gestures.projection.visible.flatMap(id => { const source = workspace.windows[id]?.source; const shown = source === undefined ? null : shownSource(source); return shown === null ? [] : [shown]; }) : []);
  const metadata = useMemo(() => new Map(catalogue.items.map(item => [sourceKey(item.source), item])), [catalogue.items]);
  const title = (id: string) => { const item = workspace.windows[id]; return item ? metadata.get(sourceKey(item.source))?.title ?? item.title ?? text.unavailable : text.unavailable; };
  const openPicker = useCallback((anchor: HTMLElement | null, direction: WorkspaceDirection = "auto", anchorId?: string, dockEdge?: WorkspaceDockEdge) => { if (!isCurrentOwner(owner)) return; setMenu(null); setPickerQuery(""); setPicker({ anchor, direction, anchorId, dockEdge }); }, [isCurrentOwner, owner]);
  const openSource = useCallback((source: WorkspaceSource, sourceTitle?: string, direction?: WorkspaceDirection, anchorId?: string, trigger?: HTMLElement, dockEdge?: WorkspaceDockEdge) => {
    if (!isCurrentOwner(owner)) return false;
    const { bounds, gap } = geometry.current;
    const from = trigger?.getBoundingClientRect(), stageRect = stage.current?.getBoundingClientRect();
    pendingOrigin.current = from && stageRect ? { x: from.left - stageRect.left, y: from.top - stageRect.top, width: from.width, height: from.height } : null;
    const id = workspaceStore.addWindow(source, { workspaceId: owner.workspaceId, title: sourceTitle, direction: direction ?? nextDirection.current, anchorId, dockEdge, bounds, gap });
    pendingOrigin.current = null;
    if (!id) { toast.show({ tone: "info", title: text.limit, owner: "workspace" }); return false; }
    if (from && stageRect) origins.current.rects.set(id, { x: from.left - stageRect.left, y: from.top - stageRect.top, width: from.width, height: from.height });
    nextDirection.current = "auto"; setPicker(null); setMenu(null); focusWindow(id, true); return true;
  }, [focusWindow, text.limit, isCurrentOwner, owner]);
  const openConversationSource = useCallback((source: ConversationSource) => openSource(source), [openSource]);
  const selectSpaceRoom = useCallback((id: string, room: SpaceRoom) => { if (isCurrentOwner(owner)) workspaceStore.showSpaceRoom(id, room, owner.workspaceId); }, [isCurrentOwner, owner]);
  /** A window's subtitle: a Space window names the room it shows, any other its catalogue subtitle. */
  const subtitle = (source: WorkspaceSource) => { const shown = source.kind === "space" ? shownSource(source) : null; return shown === null ? metadata.get(sourceKey(source))?.subtitle : metadata.get(sourceKey(shown))?.title; };
  const selectWorkspace = useCallback((id: string) => {
    if (!isCurrentOwner(owner)) return;
    gestures.cancel(); workspaceStore.selectWorkspace(id);
    const destinationOwner = ownerRef.current;
    void navigate(buildWorkspaceRoute(id), { state: productLocationState(owner.accountId) });
    requestAnimationFrame(() => { if (isCurrentOwner(destinationOwner)) stage.current?.focus({ preventScroll: true }); });
  }, [gestures.cancel, navigate, isCurrentOwner, owner]);
  const closeWindow = useCallback((id: string) => {
    if (!isCurrentOwner(owner)) return;
    const before = activeWorkspace.current;
    if (!before.windows[id]) return;
    animateWorkspaceClose(stage.current, id);
    workspaceStore.closeWindow(id, before.id);
    setMenu(null);
    requestAnimationFrame(() => { if (!isCurrentOwner(owner)) return; const next = workspaceStore.getSnapshot().document.workspaces[owner.workspaceId].focusedId; if (next) focusWindow(next, true); else stage.current?.focus(); });
    toast.show({ tone: "info", title: text.close, owner: "workspace", action: { label: text.undo, onAction: () => { if (isCurrentOwner(owner)) workspaceStore.updateWorkspace(owner.workspaceId, current => current.windows[id] ? current : insertWindow(current, before.windows[id], geometry.current)); } } });
  }, [focusWindow, text.close, text.undo, isCurrentOwner, owner]);
  const promote = useCallback((id: string) => {
    if (!isCurrentOwner(owner)) return;
    const before = activeWorkspace.current;
    const next = before.promoted?.id === id ? restorePromotion(before) : promoteWindow(before, id, geometry.current.bounds, geometry.current.gap);
    if (next === before && Object.keys(before.windows).length > 1) toast.show({ tone: "info", title: text.noPromotion, owner: "workspace" });
    else commit(next);
    setMenu(null); focusWindow(id, true);
  }, [commit, focusWindow, text.noPromotion, isCurrentOwner, owner]);
  const toggleWindowFloating = useCallback((id: string) => {
    if (!isCurrentOwner(owner)) return;
    gestures.cancel();
    workspaceStore.updateWorkspace(owner.workspaceId, current => toggleFloating(current, id, geometry.current.bounds));
    setMenu(null); focusWindow(id, true);
  }, [gestures.cancel, focusWindow, isCurrentOwner, owner]);
  const showInspector = useCallback((id: string, kind: "members" | "pins" | "files", trigger: HTMLElement | null) => { if (!isCurrentOwner(owner)) return; focusWindow(id); setMenu(null); setAppearance(null); setInspector({ id, kind, trigger }); requestAnimationFrame(() => { if (isCurrentOwner(owner)) contextColumn.reveal(); }); }, [contextColumn, focusWindow, isCurrentOwner, owner]);
  const closeInspector = useCallback(() => { if (!isCurrentOwner(owner)) return; const trigger = inspector?.trigger; setInspector(null); requestAnimationFrame(() => { if (isCurrentOwner(owner) && trigger?.isConnected) trigger.focus(); }); }, [inspector, isCurrentOwner, owner]);
  const showAppearance = useCallback((windowId: string, trigger: HTMLElement | null) => { if (!isCurrentOwner(owner)) return; setMenu(null); setInspector(null); setAppearance({ windowId, sessionId: allocateAppearanceSessionId(), trigger }); requestAnimationFrame(() => { if (isCurrentOwner(owner)) contextColumn.reveal(); }); }, [contextColumn, isCurrentOwner, owner]);
  const closeAppearance = useCallback(() => { const trigger = appearance?.trigger; setAppearance(null); requestAnimationFrame(() => { if (isCurrentOwner(owner) && trigger?.isConnected) trigger.focus(); }); }, [appearance, isCurrentOwner, owner]);
  const showMembers = useCallback((id: string, trigger: HTMLElement) => showInspector(id, "members", trigger), [showInspector]);
  const showMenu = useCallback((id: string | undefined, event: MouseEvent<HTMLElement> | KeyboardEvent<HTMLElement>) => {
    event.preventDefault(); event.stopPropagation(); gestures.cancel();
    if (!isCurrentOwner(owner)) return;
    if (id) focusWindow(id);
    const keyboard = "key" in event || (event.type !== "contextmenu" && "detail" in event && event.detail === 0);
    const rect = event.currentTarget.getBoundingClientRect();
    setMenu({ id, anchor: keyboard ? event.currentTarget : null, position: keyboard ? { x: rect.left, y: rect.bottom } : { x: (event as MouseEvent).clientX, y: (event as MouseEvent).clientY } });
  }, [focusWindow, gestures.cancel, isCurrentOwner, owner]);

  const onCommand = useCallback((command: WorkspaceCommand) => {
    if (!isCurrentOwner(owner)) return;
    const current = activeWorkspace.current, id = current.focusedId;
    if (command === "openAuto" || command === "openHorizontal" || command === "openVertical") openPicker(document.activeElement instanceof HTMLElement ? document.activeElement : null, command === "openHorizontal" ? "horizontal" : command === "openVertical" ? "vertical" : "auto");
    else if (command === "toggleNav") { if (navCollapsed) column.open(); else column.close(); }
    else if (id && command === "toggleFloating") toggleWindowFloating(id);
    else if (id && command === "promote") promote(id);
    else if (id && command === "closeWindow") closeWindow(id);
  }, [openPicker, toggleWindowFloating, promote, closeWindow, isCurrentOwner, owner, navCollapsed, column]);
  useWorkspaceShortcuts(props.accountId, onCommand, ready);

  function editSplit(split: SplitGeometry, delta: number) { const cut = Math.max(split.min, Math.min(split.max, split.cut + split.span * delta)); commit(resizeSplit(workspace, split.id, split.span ? cut / split.span : .5)); }
  function cornerControl(id: string, corner: WorkspaceCorner, rect: WorkspaceRect): { axes: "x" | "y" | "both"; label: string } | null {
    const boundaries = workspace.floating[id] ? [] : cornerBoundaries(workspace, id, corner, bounds, gap).filter(boundary => boundary.span > 0 && boundary.max > boundary.min);
    const aligned = workspace.floating[id] ? null : alignedWidthBoundary(workspace, id, corner.includes("w") ? "left" : "right", bounds, gap);
    const x = workspace.floating[id] ? bounds.width > WORKSPACE_MIN_WIDTH : aligned ? aligned.maxDelta > aligned.minDelta : boundaries.some(boundary => boundary.axis === "x");
    const y = workspace.floating[id] ? bounds.height > WORKSPACE_MIN_HEIGHT : boundaries.some(boundary => boundary.axis === "y");
    if (!x && !y) return null;
    const column = !aligned && boundaries.some(boundary => boundary.axis === "x" && boundary.rect.height > rect.height + 1);
    return { axes: x && y ? "both" : x ? "x" : "y", label: column ? y ? text.resizeColumnAndRow : text.resizeColumn : x && y ? text.resize : x ? text.resizeWidth : text.resizeHeight };
  }
  function handleKeyboard(event: KeyboardEvent<HTMLDivElement>) {
    if (!isCurrentOwner(owner)) return;
    if (event.nativeEvent.isComposing || isWorkspaceEditingTarget(event.target)) return;
    if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) { showMenu(undefined, event); return; }
    if (event.key === "Escape") { gestures.cancel(); if (workspace.promoted) commit(restorePromotion(workspace)); else { setArrange(false); setResizeMode(false); } return; }
    if (event.ctrlKey && event.shiftKey && event.key === "Enter" && !event.altKey) { event.preventDefault(); setArrange(value => !value); return; }
    if (!arrange || event.ctrlKey || event.altKey || event.metaKey) return;
    const key = event.key.toLowerCase();
    if (/^[1-9]$/.test(key)) { event.preventDefault(); selectWorkspace(state.document.order[Number(key) - 1]); return; }
    if (key === "r") { setResizeMode(value => !value); event.preventDefault(); return; }
    if (key === "h" || key === "v") { nextDirection.current = key === "h" ? "horizontal" : "vertical"; setAnnouncement(key === "h" ? text.nextHorizontal : text.nextVertical); return; }
    if (key === "o") { openPicker(stage.current); return; }
    if (key === "s") { setForm({ kind: "save", anchor: stage.current, owner }); return; }
    if (key === "p") { showMenu(undefined, event); return; }
    const id = workspace.focusedId; if (!id) return;
    if (key === "f") { event.preventDefault(); toggleWindowFloating(id); return; }
    if (key === "delete") { event.preventDefault(); closeWindow(id); return; }
    if (key === "enter" && !(event.target instanceof Element && event.target.closest("button,a"))) { event.preventDefault(); promote(id); return; }
    if (event.key.startsWith("Arrow")) {
      event.preventDefault();
      const direction = event.key.slice(5).toLowerCase() as "left" | "right" | "up" | "down";
      if (resizeMode) { const corner: WorkspaceCorner = direction === "left" ? "sw" : direction === "right" ? "se" : direction === "up" ? "ne" : "se"; const candidates = cornerBoundaries(workspace, id, corner, bounds, gap); const split = candidates.find(item => item.axis === (direction === "left" || direction === "right" ? "x" : "y")); if (split) editSplit(split, direction === "left" || direction === "up" ? -.05 : .05); }
      else { const next = neighboringWindow(gestures.projection, id, direction); if (next) { if (event.shiftKey) commit(swapWindows(workspace, id, next)); else focusWindow(next, true); } }
    }
  }

  /** Deletes the open canvas (#111), never the last one, after a confirm that says what goes. */
  async function deleteWorkspace() {
    if (!isCurrentOwner(owner) || state.document.order.length <= 1) return;
    setMenu(null);
    const answer = await confirm({ title: text.deleteTitle, description: text.deleteBody, details: workspace.name, confirmLabel: text.delete, cancelLabel: text.cancel, tone: "danger", initialFocus: "cancel",
      target: { key: `workspace-delete:${owner.accountId}:${owner.workspaceId}:${owner.generation}`, isCurrent: () => isCurrentOwner(owner) } });
    if (answer.status === "confirmed" && isCurrentOwner(owner)) workspaceStore.removeWorkspace(owner.workspaceId);
  }

  /** A new canvas at the end of the strip, opened at once. */
  function addCanvas() {
    if (!isCurrentOwner(owner)) return;
    const id = workspaceStore.addWorkspace(`${text.workspaces} ${state.document.order.length + 1}`);
    if (id) void navigate(buildWorkspaceRoute(id), { state: productLocationState(props.accountId) });
  }

  async function submitForm(value: string) {
    const session = form;
    if (!session || !isCurrentOwner(session.owner) || formRef.current !== session) return;
    if (session.kind === "rename") workspaceStore.renameWorkspace(session.owner.workspaceId, value);
    else {
      const existing = workspaceStore.getSnapshot().document.templates.find(template => template.name === value);
      const current = () => isCurrentOwner(session.owner) && formRef.current === session
        && (!existing || workspaceStore.getSnapshot().document.templates.some(template => template === existing));
      if (existing) {
        const answer = await confirm({ title: text.replaceTitle, description: text.replaceBody, details: value, confirmLabel: text.replace, cancelLabel: text.cancel, tone: "danger",
          target: { key: `workspace-template:${session.owner.accountId}:${session.owner.workspaceId}:${existing.id}:${session.owner.generation}`, isCurrent: current } });
        if (answer.status !== "confirmed" || !current()) return;
      }
      // saveTemplate snapshots the active slot; current() pins that slot and account
      // immediately before this synchronous write, with no await in between.
      if (!current()) return;
      const saved = workspaceStore.saveTemplate(value, existing?.id);
      if (saved && isCurrentOwner(session.owner) && formRef.current === session) toast.show({ tone: "positive", title: text.saved, owner: "workspace" });
    }
    if (isCurrentOwner(session.owner) && formRef.current === session) setForm(null);
    return { ok: true as const };
  }
  const presetItems: HubMenuEntry[] = (["dwindle", "master", "columns", "balanced"] as const).map(preset => ({ id: preset, label: preset === "dwindle" ? text.auto : text[preset], onSelect: () => { commit(applyPreset(workspace, preset, bounds, gap)); setMenu(null); } }));
  const workspaceItems: HubMenuEntry[] = [
    ...(navCollapsed ? [{ id: "show-column", label: text.showColumn, icon: <PanelLeftOpen size={16} />, onSelect: column.open }] : []),
    { id: "add", label: text.add, icon: <Plus size={16} />, onSelect: () => openPicker(stage.current) },
    { kind: "submenu", id: "add-column", label: text.addColumn, icon: <Columns3 size={16} />, items: ([
      ["left", text.dockLeft], ["right", text.dockRight],
    ] as const).map(([edge, label]) => ({ id: `add-${edge}`, label, onSelect: () => openPicker(stage.current, "auto", undefined, edge) })) },
    { kind: "submenu", id: "layout", label: text.layout, icon: <Grid2X2 size={16} />, items: presetItems },
    { id: "save", label: text.save, icon: <Save size={16} />, onSelect: () => { if (!isCurrentOwner(owner)) return; setMenu(null); setForm({ kind: "save", anchor: stage.current, owner }); } },
    ...(state.document.templates.length ? [{ kind: "submenu" as const, id: "saved", label: text.savedLayouts, items: state.document.templates.map(template => ({ id: template.id, label: template.name, onSelect: () => { if (!isCurrentOwner(owner)) return; workspaceStore.applyTemplate(template.id, owner.workspaceId); setMenu(null); } })) }] : []),
    { kind: "checkbox", id: "gaps", label: text.gaps, checked: workspace.gaps, onCheckedChange: checked => commit({ ...workspace, gaps: checked }) },
    { id: "arrange", label: arrange ? text.done : text.arrange, icon: <Keyboard size={16} />, onSelect: () => { setArrange(value => !value); setMenu(null); stage.current?.focus(); } },
    { id: "rename", label: text.rename, onSelect: () => { if (!isCurrentOwner(owner)) return; setMenu(null); setForm({ kind: "rename", anchor: stage.current, owner }); } },
    { kind: "separator", id: "danger" },
    ...(state.document.order.length > 1 ? [{ id: "delete", label: text.deleteWorkspace, tone: "danger" as const, icon: <Trash2 size={16} />, onSelect: deleteWorkspace }] : []),
  ];
  function windowItems(id: string): HubMenuEntry[] {
    const item = workspace.windows[id]; if (!item) return workspaceItems; const view = shownSource(item.source);
    return [
      { id: "float", label: workspace.floating[id] ? text.tile : text.float, icon: <PanelTop size={16} />, onSelect: () => toggleWindowFloating(id) },
      { id: "promote", label: workspace.promoted?.id === id ? text.restore : text.promote, icon: <Columns3 size={16} />, onSelect: () => promote(id) },
      { kind: "submenu", id: "dock", label: text.dock, icon: <Grid2X2 size={16} />, items: ([
        ["left", text.dockLeft], ["right", text.dockRight], ["top", text.dockTop], ["bottom", text.dockBottom],
      ] as const).map(([edge, label]) => ({ id: `dock-${edge}`, label, onSelect: () => {
        if (!isCurrentOwner(owner)) return;
        workspaceStore.updateWorkspace(owner.workspaceId, current => dockWindow(current, id, edge, bounds, gap));
        setMenu(null); focusWindow(id, true);
      } })) },
      { kind: "submenu", id: "swap", label: text.swap, icon: <ArrowLeftRight size={16} />, items: Object.keys(workspace.windows).filter(other => other !== id).map(other => ({ id: other, label: title(other), onSelect: () => { commit(swapWindows(workspace, id, other)); setMenu(null); } })), disabled: Object.keys(workspace.windows).length < 2 },
      { kind: "submenu", id: "move", label: text.move, items: state.document.order.filter(other => other !== workspace.id).map(other => ({ id: other, label: state.document.workspaces[other].name, disabled: Object.keys(state.document.workspaces[other].windows).length >= MAX_WORKSPACE_WINDOWS, onSelect: () => { if (!isCurrentOwner(owner)) return; const destination = workspaceStore.getSnapshot().document.workspaces[other]; if (!destination || Object.keys(destination.windows).length >= MAX_WORKSPACE_WINDOWS) return; const moved = workspaceStore.updateWorkspace(other, current => insertWindow(current, item, { bounds, gap })); if (moved && isCurrentOwner(owner)) workspaceStore.closeWindow(id, owner.workspaceId); setMenu(null); } })) },
      { kind: "separator", id: "open-direction" },
      { id: "beside", label: text.openBeside, onSelect: () => openPicker(stage.current, "horizontal", id) },
      { id: "below", label: text.openBelow, onSelect: () => openPicker(stage.current, "vertical", id) },
      ...(view !== null && view.kind !== "dm" && view.kind !== "pins" && view.kind !== "files" ? [{ id: "members", label: text.members, onSelect: () => showInspector(id, "members", stage.current) }] : []),
      ...(view !== null && ["group", "channel"].includes(view.kind) ? [{ id: "pins", label: text.pins, onSelect: () => showInspector(id, "pins", stage.current) }] : []),
      ...(view !== null && ["dm", "group", "channel"].includes(view.kind) ? [{ id: "files", label: text.files, onSelect: () => showInspector(id, "files", stage.current) },
        { id: "appearance", label: messages.messages.appearanceOpen, icon: <Paintbrush size={16} />, onSelect: () => showAppearance(id, stage.current) }] : []),
      { kind: "separator", id: "close-separator" },
      { id: "close", label: text.close, icon: <X size={16} />, onSelect: () => closeWindow(id) },
    ];
  }
  const menuItems = menu?.split ? [{ id: "equal", label: text.equalSplit, onSelect: () => { commit(resizeSplit(workspace, menu.split!, .5)); setMenu(null); } }] : menu?.id ? windowItems(menu.id) : workspaceItems;
  const dropTarget = gestures.guide?.intent.target;
  const dropLabel = !dropTarget ? "" : dropTarget.kind === "outer"
    ? { left: text.dockLeft, right: text.dockRight, top: text.dockTop, bottom: text.dockBottom }[dropTarget.edge]
    : `${{ left: text.dropLeft, right: text.dropRight, top: text.dropAbove, bottom: text.dropBelow,
      center: gestures.movingId && !workspace.windows[gestures.movingId] ? text.add : text.dropSwap }[dropTarget.edge]} · ${title(dropTarget.windowId)}`;
  // The catalogue can hold thousands of rows. They are built once per catalogue, query or window
  // count, never for a gesture's re-render (pickup, a new drop target, release); the handlers
  // read the latest state when they run.
  const rowState = useRef({ openSource, gestures, picker, windowCount: Object.keys(workspace.windows).length });
  rowState.current = { openSource, gestures, picker, windowCount: Object.keys(workspace.windows).length };
  const filter = useCallback((query: string) => catalogue.items.filter(item => `${item.title} ${item.subtitle ?? ""}`.toLocaleLowerCase(locale).includes(query.toLocaleLowerCase(locale))), [catalogue.items, locale]);
  const spaceRows = useCallback(() => catalogue.spaces.filter(space => !space.loaded).map(space => <button type="button" key={space.id} className="workspace-space-row" onClick={() => { void catalogue.loadSpace(space.id); }}><span data-type="nav-item" data-user-text="">{space.name}</span><Plus size={16} aria-hidden="true" /></button>), [catalogue.spaces, catalogue.loadSpace]);
  const sourceRows = useCallback((items: typeof catalogue.items, dialog = false) => items.map(item => {
    const Icon = workspaceSourceIcon(item.source.kind);
    return <button type="button" key={sourceKey(item.source)} className="workspace-source-row" onClick={event => { const row = rowState.current; if (!row.gestures.justDragged()) row.openSource(item.source, item.title, dialog ? row.picker?.direction : undefined, dialog ? row.picker?.anchorId : undefined, event.currentTarget, dialog ? row.picker?.dockEdge : undefined); }}
      onPointerDown={event => { const row = rowState.current; if (!dialog && row.windowCount < MAX_WORKSPACE_WINDOWS) row.gestures.source({ id: `window-${crypto.randomUUID()}`, source: item.source, title: item.title }, event); }}>
      <Icon size={16} aria-hidden="true" /><span><strong data-type="nav-item" data-user-text="">{item.title}</strong>{item.subtitle && <small data-type="caption" data-user-text="">{item.subtitle}</small>}</span><Plus size={16} aria-hidden="true" />
    </button>;
  }), []);
  const navMatches = useMemo(() => filter(navQuery), [filter, navQuery]);
  const navList = useMemo(() => <div className="workspace-source-list">{spaceRows()}{catalogue.loading ? <p data-type="caption">{text.sourceLoading}</p> : sourceRows(navMatches)}{!catalogue.loading && navMatches.length === 0 && <p data-type="caption">{text.sourceEmpty}</p>}</div>,
    [spaceRows, sourceRows, navMatches, catalogue.loading, text.sourceLoading, text.sourceEmpty]);
  const pickerMatches = picker === null ? [] : filter(pickerQuery);
  const strip = useRef<HTMLDivElement | null>(null);
  const { reduced } = useAppearance();
  useCanvasStrip(strip, workspace.id, ready ? state.document.order.length : 0, reduced.motion);

  const inspectorWindow = inspector === null ? undefined : workspace.windows[inspector.id];
  const inspectorSource = inspectorWindow === undefined ? null : shownSource(inspectorWindow.source);
  const inspectorLocked = useChatLockHides(inspectorSource === null ? null : lockableChat(inspectorSource));
  useEffect(() => { if (inspectorLocked) setInspector(null); }, [inspectorLocked]);
  if (isMobileRuntime()) return <p className="workspace-desktop-only">{text.desktopOnly}</p>;
  if (!ready) return null;
  // The parked windows and the arrange mode live in the column (or its rail), never over a window's
  // composer (#78).
  const parkedItems = gestures.projection.parked.map(id => ({ id, label: title(id), onSelect: () => focusWindow(id, true) }));
  const parkedLabel = `${parkedItems.length} ${text.parked}`;
  const endArrange = arrange && <HubButton variant="ghost" size="xs" onClick={() => { setArrange(false); setResizeMode(false); }}>{text.arrange} · Esc</HubButton>;
  return <>
    <NavSlot label={text.workspaces} header={<div className="workspace-nav-heading"><h2 data-type="section-label">{text.workspaces}</h2><span className="workspace-nav-tools"><HubMenu label={text.layout} items={workspaceItems} trigger={{ kind: "icon", icon: <MoreHorizontal size={16} />, size: "sm" }} />{hasWindows && <HubIconButton size="sm" label={text.hideColumn} pressed icon={<PanelLeftClose size={16} aria-hidden="true" />} onClick={column.close} />}</span></div>}>
      <nav className="workspace-nav" aria-label={text.workspaces}>
        {/* The canvases as one scrolling strip right under the heading (#111, #122): each its number,
            the open one its name too; "+" pinned after it adds one; a canvas's own menu renames or
            deletes it. */}
        <div className="workspace-strip-row">
        <div ref={strip} className="workspace-strip" role="list" aria-label={text.workspaces}>
          {state.document.order.map((id, index) => {
            const item = state.document.workspaces[id], current = id === workspace.id;
            return <HubTooltip key={id} content={<span data-user-text="">{item.name}</span>} disabled={current}>
              <button type="button" role="listitem" className="workspace-strip-item" aria-current={current ? "page" : undefined}
                aria-label={`${index + 1}: ${item.name}`} onClick={() => selectWorkspace(id)}
                onContextMenu={event => { const position = { x: event.clientX, y: event.clientY }; event.preventDefault();
                  if (!current) selectWorkspace(id);
                  // The canvas's own menu (rename, delete) opens once it is the open canvas.
                  requestAnimationFrame(() => setMenu({ position, anchor: null }));
                }}>
                <span data-type="meta" data-numeric="">{index + 1}</span>
                {current && <span className="workspace-strip-name" data-type="nav-item" data-user-text="">{item.name}</span>}
              </button>
            </HubTooltip>;
          })}
        </div>
          {state.document.order.length < MAX_WORKSPACES && <HubIconButton size="sm" label={text.newCanvas} icon={<Plus size={14} />} onClick={addCanvas} />}
        </div>
        <HubTextField className="workspace-source-search" leading={<Search size={15} aria-hidden="true" />} value={navQuery} onChange={event => setNavQuery(event.target.value)} placeholder={text.searchSources} aria-label={text.searchSources} />
        {(parkedItems.length > 0 || arrange) && <div className="workspace-context-hud">{parkedItems.length > 0 && <HubMenu label={parkedLabel} items={parkedItems} />}{endArrange}</div>}
        {navList}
      </nav>
    </NavSlot>
    <main className="workspace-route" data-workspace-id={workspace.id} data-nav-collapsed={navCollapsed ? "" : undefined}
      onDoubleClick={event => { if (event.target === event.currentTarget || event.target === stage.current) openPicker(stage.current); }}
      onContextMenu={event => { if (event.target === event.currentTarget || event.target === stage.current) showMenu(undefined, event); }}>
      {/* Folded away, the column leaves no rail: a reveal button fades in near the left edge
          (#110, #206). The zone itself passes the pointer through; the button opens at once. */}
      {navCollapsed && createPortal(
        <div ref={column.edgeRef} className="workspace-column-edge">
          <HubIconButton className="workspace-column-reveal" size="md" label={text.showColumn}
            icon={<PanelLeftOpen size={16} aria-hidden="true" />} onClick={column.open} />
        </div>,
        document.body,
      )}
      <div ref={stage} className={`workspace-stage${gestures.active ? " is-manipulating" : ""}`} style={{ cursor: gestures.cursor }} role="region" tabIndex={0} aria-label={`${text.workspaces}: ${workspace.name}`} aria-description={Object.keys(workspace.windows).length ? undefined : text.workspaceEmpty}
        onKeyDown={handleKeyboard}>
        {/* Keep mounted frames in identity order: moving keyed DOM nodes interrupts their native animations. */}
        {Object.keys(gestures.presentation.windows).filter(id => gestures.projection.rects.has(id)).map(id => { const item = gestures.presentation.windows[id]; const rect = gestures.projection.rects.get(id); if (!item || !rect) return null; const meta = metadata.get(sourceKey(item.source)); return <WorkspaceWindow key={`${workspace.id}:${id}`} window={item} title={meta?.title ?? item.title ?? text.unavailable} subtitle={subtitle(item.source)} focused={workspace.focusedId === id} floating={Boolean(gestures.presentation.floating[id])} floatingLayer={floatingLayers.get(id)} moving={gestures.movingId === id} hiddenCutSides={[...(paneEdges.hidden.get(id) ?? [])].join(" ")} {...props} text={text} onFocus={focusWindow} onMove={gestures.move} onPromote={promote} onToggleFloating={toggleWindowFloating} onClose={closeWindow} onMenu={showMenu} onOpenSource={openConversationSource} onSelectRoom={selectSpaceRoom} onMembers={showMembers} />; })}
        {!gestures.active && paneEdges.seams.map(seam => <span key={`${seam.axis}:${seam.x}:${seam.y}:${seam.length}`} className={`workspace-seam is-${seam.axis}`}
          data-focused={seam.focused ? "" : undefined}
          style={{ left: seam.x, top: seam.y, "--workspace-seam-length": `${seam.length}px` } as CSSProperties} />)}
        {ready && stageMeasured && callOwner !== null && !isMobileRuntime() && <WorkspaceCallPanel accountId={props.accountId}
          bounds={stageBounds} slot={callSlot} hidden={callPanel.hidden} aboveLayer={callPanelAboveLayer}
          onHide={hideCanvasCallPanel} />}
        {ready && callOwner !== null && callPanel.hidden && (
          <div className="workspace-call-return" style={{ zIndex: callPanelAboveLayer }}>
            <HubButton size="sm" variant="secondary" icon={<PhoneCall size={14} aria-hidden="true" />}
              onClick={() => { showCanvasCallPanel(); }}>{messages.calls.showCall}</HubButton>
          </div>
        )}
        {gestures.guide && <WorkspaceDropGuide rect={gestures.guide.rect} zone={gestures.guide.intent.zoneRect} label={dropLabel}
          kind={gestures.guide.intent.target.kind} edge={gestures.guide.intent.target.edge} />}
        {gestures.snap && (gestures.snap.x !== null || gestures.snap.y !== null) && <div className="workspace-snap-guides" aria-hidden="true">
          {gestures.snap.x !== null && <span className="workspace-snap-guide is-x" style={{ left: gestures.snap.x }} />}
          {gestures.snap.y !== null && <span className="workspace-snap-guide is-y" style={{ top: gestures.snap.y }} />}
        </div>}
        {!gestures.active && gestures.projection.splits.map(split => <button key={split.id} type="button" className={`workspace-separator is-${split.axis}`} role="separator" aria-label={split.axis === "x" ? text.resizeColumn : text.resizeRow} aria-orientation={split.axis === "x" ? "vertical" : "horizontal"} aria-valuenow={Math.round(split.ratio * 100)} aria-valuemin={Math.round(split.min / split.span * 100)} aria-valuemax={Math.round(split.max / split.span * 100)} style={split.axis === "x" ? { left: split.rect.x + split.cut + (layoutGap(workspace.gaps, gap) / 2) - 5, top: split.rect.y, width: 10, height: split.rect.height } : { left: split.rect.x, top: split.rect.y + split.cut + (layoutGap(workspace.gaps, gap) / 2) - 5, height: 10, width: split.rect.width }} onPointerDown={event => gestures.split(split, event)} onKeyDown={event => { if (event.key.startsWith("Arrow")) { event.preventDefault(); event.stopPropagation(); editSplit(split, event.key === "ArrowLeft" || event.key === "ArrowUp" ? -.05 : .05); } }} onContextMenu={event => { event.preventDefault(); setMenu({ split: split.id, anchor: event.currentTarget, position: { x: event.clientX, y: event.clientY } }); }} />)}
        {!gestures.active && gestures.projection.visible.flatMap(id => {
          const rect = gestures.projection.rects.get(id)!;
          return (["nw", "ne", "sw", "se"] as const).flatMap(corner => {
            const control = cornerControl(id, corner, rect);
            if (!control) return [];
            const { axes } = control;
            const label = `${control.label}: ${title(id)}`;
            return [<button type="button" key={`${id}:${corner}`} className={`workspace-corner is-${corner}${workspace.floating[id] ? " is-floating" : ""}${workspace.focusedId === id ? " is-focused" : ""}`} data-resize-axis={axes} aria-label={label}
              style={{ "--workspace-floating-layer": floatingLayers.get(id), left: rect.x + (corner.includes("e") ? rect.width - 14 : 0), top: rect.y + (corner.includes("s") ? rect.height - 14 : 0) } as CSSProperties}
              onPointerDown={event => gestures.corner(id, corner, event)}
              onKeyDown={event => { if (event.key.startsWith("Arrow")) {
                event.preventDefault(); event.stopPropagation();
                const delta = { x: axes !== "y" ? event.key === "ArrowLeft" ? -20 : event.key === "ArrowRight" ? 20 : 0 : 0, y: axes !== "x" ? event.key === "ArrowUp" ? -20 : event.key === "ArrowDown" ? 20 : 0 : 0 };
                if (delta.x || delta.y) commit(resizeCorner(workspace, id, corner, delta, bounds, gap));
              } }} />];
          });
        })}
      </div>
      <span className="workspace-sr" aria-live="polite">{announcement}</span>
    </main>
    {appearance && appearanceTarget && layoutDocument?.accountId === props.accountId && <ContextSlot title={messages.messages.appearanceTitle}><MessagesAppearanceInspector key={appearance.sessionId} document={layoutDocument} sessionId={appearance.sessionId} target={appearanceTarget} onClose={closeAppearance} /></ContextSlot>}
    {inspector && inspectorSource && !inspectorLocked && <ContextSlot title={text[inspector.kind]}><WorkspaceSourceInspector source={inspectorSource} accountId={props.accountId} contacts={props.contacts} onSnapshot={props.onSnapshot} kind={inspector.kind} onClose={closeInspector} onOpenSource={openConversationSource} /></ContextSlot>}
    {menu && <HubContextMenuLayer label={menu.id ? title(menu.id) : workspace.name} items={menuItems} position={menu.position} anchor={menu.anchor} onClose={() => setMenu(null)} focusFallback={() => stage.current} />}
    <HubDialog open={picker !== null} onClose={() => setPicker(null)} title={text.add} closeLabel={text.cancel} size="sm" morphFrom={picker?.anchor}><div className="workspace-source-picker"><HubTextField className="workspace-source-search" leading={<Search size={15} aria-hidden="true" />} autoFocus value={pickerQuery} aria-label={text.searchSources} placeholder={text.searchSources} onChange={event => setPickerQuery(event.target.value)} /><div className="workspace-source-list">{spaceRows()}{sourceRows(pickerMatches, true)}{pickerMatches.length === 0 && <p data-type="caption">{text.sourceEmpty}</p>}</div></div></HubDialog>
    <HubPromptDialog open={form !== null} onClose={() => setForm(null)} title={form?.kind === "save" ? text.save : text.rename} fieldLabel={text.name} value={workspace.name} maxLength={80} submitLabel={form?.kind === "save" ? text.save : text.rename} cancelLabel={text.cancel} morphFrom={form?.anchor} validate={value => value.trim().length ? null : text.emptyName} onSubmit={submitForm} />
  </>;
}
