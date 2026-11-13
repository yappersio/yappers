// One Space menu for every Space surface (0.0.1 test #217): the dock/switcher tile, Home's
// "Spaces by recent activity" row, the Spaces page card and the phone's Space row all open this
// set of entries. The dock's own pin, folder, notification, mirror and leave actions live here
// once; the other surfaces only add the target props the shared menu primitive already provides.
//
// "Mark all as read" calls the Space-wide command (#217); it shows only while a loaded channel
// list or dashboard says the Space has unread messages.

import { ArrowDown, ArrowUp, Building2, CheckCheck, FolderInput, FolderMinus, FolderPlus, LogOut, Pin, PinOff, Settings, UserPlus } from "lucide-react";
import { Suspense, lazy, useRef, useState, type ReactNode } from "react";
import { useNavigate } from "react-router";
import { useStore } from "zustand";

import type { ScopedSpaceSummary, ScopedSyncingSpace } from "../../bridge/scopedSpacesBridge";
import { createDockFolderAndMove } from "../dock/dockCommitWorkflow";
import { loadPixelBuildingPicker } from "../../shared/experiences/pixel/decor/loadBuildingPicker";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { HubContextMenu, HubContextMenuLayer, type ContextMenuPosition, type HubContextMenuTargetProps, type HubMenuEntry } from "../../shared/ui/primitive/HubMenu";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { buildSpaceRoute } from "../../app/router/routeDescriptors";
import { spaceActionLocationState } from "../../app/shell/spaceIntents";
import { useSyncingSpaceActions } from "../../app/shell/SyncingSpaceDialog";
import { useScopedSpaceQuery, scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY, SCOPED_SPACES_DASHBOARD_KEY, scopedChannelsKey } from "./scopedSpaceQueryRuntime";
import { markScopedSpaceRead } from "./scopedSpaceReadActions";
import { usableScopedPermissions, scopedMayMirror, scopedSpaceCapabilities } from "./scopedSpaceCapabilities";
import { canOpenSpaceSettings } from "./ScopedSpaceSettingsSections";
import { useMirrorControls, mirrorMenuEntry } from "./ScopedMirrorControl";
import { spaceNotificationsMenuEntry } from "../../app/notifications/spaceNotificationsMenu";
import { useNotificationPreferences } from "../../app/notifications/notificationPreferences";
import { notificationLevelsStore } from "../../app/notifications/notificationLevels";
import { CALL_NOT_ENDED, heldSpaceCall, spaceCallLine, withCallLines } from "../calls/callImpact";
import { leaveScopedSpaceAction } from "./scopedModerationActions";
import { useI18n } from "../../i18n/I18nProvider";
import { entityRefKey, type PersistedEntityRef } from "../../shared/entities/EntityRef";
import { nextDockFolderId } from "../../state/layout/dockMutations";
import { uiLayoutStore, useUiLayoutStore, type UiLayoutCommitResult } from "../../state/layout/uiLayoutStore";
import type { DockLayout } from "../../state/layout/schema";

const LazyBuildingPicker = lazy(() => loadPixelBuildingPicker().then((module) => ({
  default: module.BuildingPicker,
})));

interface SpaceMenu {
  label: string;
  entries: HubMenuEntry[];
  dialogs: ReactNode;
}

function listedSpace(accountId: string, spaceId: string): {
  summary: ScopedSpaceSummary | null;
  syncing: ScopedSyncingSpace | null;
} {
  const entry = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  if (entry?.kind !== "spaceList") return { summary: null, syncing: null };
  return {
    summary: entry.spaces.find((space) => space.spaceId === spaceId) ?? null,
    syncing: entry.syncing.find((space) => space.spaceId === spaceId) ?? null,
  };
}

function dockPlacement(dock: DockLayout | null, spaceId: string) {
  const ref: PersistedEntityRef = { kind: "space", spaceId };
  const key = entityRefKey(ref);
  if (dock === null) return { ref, pinned: false, folderId: null, docked: false };
  const pinned = dock.pinned.some((entry) => entityRefKey(entry) === key);
  const direct = dock.order.some((entry) => entry.kind === "space" && entityRefKey(entry) === key);
  const folder = Object.entries(dock.folders).find(([, value]) =>
    value.children.some((entry) => entityRefKey(entry) === key),
  );
  return { ref, pinned, folderId: folder?.[0] ?? null, docked: pinned || direct || folder !== undefined };
}

/** The entries and dialogs of one Space's menu. */
function useSpaceMenu(accountId: string, spaceId: string, fallbackName: string): SpaceMenu {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const confirm = useConfirm();
  const text = messages.shell.switcher;
  const { summary, syncing } = listedSpace(accountId, spaceId);
  const layout = useUiLayoutStore((state) => state.accountId === accountId ? state.document : null);
  const placement = dockPlacement(layout?.dock ?? null, spaceId);
  const folders = layout?.dock.folders ?? {};
  const pixel = useStore(appliedAppearanceStore, (state) => state.effective.experience === "pixel");
  const mirrors = useMirrorControls(accountId);
  const syncingActions = useSyncingSpaceActions();
  // The notification entries read these stores; subscribing keeps an open menu's mute state fresh.
  useNotificationPreferences((state) => state.preferences);
  useStore(notificationLevelsStore, (state) => state.levels);
  // #217: the loaded unread counts decide whether "Mark all as read" has anything to do.
  const dashboardEntry = useScopedSpaceQuery(accountId, SCOPED_SPACES_DASHBOARD_KEY);
  const channelsEntry = useScopedSpaceQuery(accountId, scopedChannelsKey(spaceId));
  const [buildingTarget, setBuildingTarget] = useState<{ spaceId: string; name: string } | null>(null);
  const buildingRequest = useRef(0);
  const name = summary?.name ?? fallbackName;
  const label = text.itemMenu(name);

  async function commit(action: Promise<UiLayoutCommitResult>): Promise<void> {
    const result = await action;
    if (result.status === "failed") {
      toast.show({ tone: "warning", title: text.layoutFailed, dedupeKey: "shell:switcher-layout" });
    }
  }

  async function openBuildingPicker(): Promise<void> {
    const request = ++buildingRequest.current;
    try {
      await loadPixelBuildingPicker();
      if (request === buildingRequest.current) setBuildingTarget({ spaceId, name });
    } catch {
      if (request === buildingRequest.current) {
        toast.show({ tone: "warning", title: messages.experiencePixel.building.loadFailed,
          dedupeKey: "pixel:building-picker-load" });
      }
    }
  }

  function openSpaceAction(action: "invite" | "settings"): void {
    void navigate(buildSpaceRoute(spaceId), { state: spaceActionLocationState(accountId, action) });
  }

  if (syncing !== null) {
    return {
      label,
      entries: syncingActions.menuEntries(accountId, spaceId, name),
      dialogs: null,
    };
  }

  if (summary === null) return { label, entries: [], dialogs: null };

  const channelUnread = channelsEntry?.kind === "channels"
    ? channelsEntry.channels.reduce((total, channel) => total + channel.unreadCount, 0)
    : null;
  const dashboardUnread = dashboardEntry?.kind === "spacesDashboard"
    ? dashboardEntry.spaces.find((space) => space.spaceId === spaceId)?.unreadCount ?? null
    : null;
  const unread = channelUnread ?? dashboardUnread;
  const showMarkRead = unread === null || unread > 0;

  const store = uiLayoutStore.getState();
  const entries: HubMenuEntry[] = [];
  if (showMarkRead) {
    entries.push({
      id: "mark-read",
      label: messages.scopedSpaces.markAllRead,
      icon: <CheckCheck size={14} aria-hidden="true" />,
      onSelect: () => {
        void markScopedSpaceRead(scopedSpaceQueryStore, spaceId).catch(() => {
          toast.show({
            tone: "danger",
            title: messages.scopedSpaces.markAllReadFailed,
            dedupeKey: `space-mark-read:${spaceId}`,
          });
        });
      },
    });
  }
  entries.push(
    placement.pinned
      ? { id: "unpin", label: text.unpin, icon: <PinOff size={14} aria-hidden="true" />,
          onSelect: () => void commit(store.unpin(placement.ref)) }
      : { id: "pin", label: text.pin, icon: <Pin size={14} aria-hidden="true" />,
          onSelect: () => void commit(store.pin(placement.ref)) },
  );

  if (placement.docked) {
    entries.push(
      { id: "earlier", label: text.moveEarlier, icon: <ArrowUp size={14} aria-hidden="true" />,
        onSelect: () => void commit(store.move(placement.ref, "up")) },
      { id: "later", label: text.moveLater, icon: <ArrowDown size={14} aria-hidden="true" />,
        onSelect: () => void commit(store.move(placement.ref, "down")) },
    );
  }

  if (placement.folderId === null) {
    entries.push({
      kind: "submenu",
      id: "group",
      label: text.moveToGroup,
      icon: <FolderInput size={14} aria-hidden="true" />,
      items: [
        ...Object.entries(folders).map(([folderId, folder]): HubMenuEntry => ({
          id: `group:${folderId}`,
          label: folder.label,
          onSelect: () => void commit(store.moveToFolder(placement.ref, folderId)),
        })),
        {
          id: "new-group",
          label: text.newGroup,
          icon: <FolderPlus size={14} aria-hidden="true" />,
          onSelect: async () => {
            const document = uiLayoutStore.getState().document;
            if (document === null) return;
            const folderId = nextDockFolderId(document);
            await commit(
              createDockFolderAndMove(
                () => uiLayoutStore.getState().createFolder(folderId, messages.dock.newGroup),
                () => uiLayoutStore.getState().moveToFolder(placement.ref, folderId),
              ),
            );
          },
        },
      ],
    });
  } else {
    entries.push({
      id: "ungroup",
      label: text.removeFromGroup,
      icon: <FolderMinus size={14} aria-hidden="true" />,
      onSelect: () => void commit(store.removeFromFolder(placement.ref)),
    });
  }

  if (pixel) {
    entries.push({
      id: "building",
      label: messages.experiencePixel.building.choose,
      icon: <Building2 size={14} aria-hidden="true" />,
      onSelect: () => void openBuildingPicker(),
    });
  }

  entries.push(spaceNotificationsMenuEntry(spaceId, messages.notifications));
  if (scopedMayMirror(summary)) {
    entries.push(mirrorMenuEntry(mirrors(spaceId), messages.scopedSpaces.mirrorOnDevice));
  }

  if (scopedSpaceCapabilities(summary).invite) {
    entries.push({
      id: "invite",
      label: messages.scopedSpaces.invitePeople,
      icon: <UserPlus size={14} aria-hidden="true" />,
      onSelect: () => openSpaceAction("invite"),
    });
  }
  if (canOpenSpaceSettings(summary.isOwner, usableScopedPermissions(summary))) {
    entries.push({
      id: "settings",
      label: messages.scopedSpaces.spaceSettings,
      icon: <Settings size={14} aria-hidden="true" />,
      onSelect: () => openSpaceAction("settings"),
    });
  }

  if (!summary.isOwner) {
    entries.push(
      { kind: "separator", id: "separator" },
      {
        id: "leave",
        label: text.leaveSpace,
        tone: "danger",
        icon: <LogOut size={14} aria-hidden="true" />,
        onSelect: () => {
          const call = heldSpaceCall(spaceId);
          void confirm({
            title: messages.scopedSpaces.leaveSpaceTitle,
            description: withCallLines(
              messages.scopedSpaces.leaveSpaceDetail,
              call === null ? [] : [spaceCallLine(messages.calls, call)],
            ),
            confirmLabel: messages.scopedSpaces.leaveSpace,
            tone: "danger",
            target: {
              key: `space-menu:${spaceId}`,
              isCurrent: () => {
                const entry = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
                return entry?.kind === "spaceList" && entry.spaces.some((space) => space.spaceId === spaceId);
              },
            },
            action: async () => {
              const result = await leaveScopedSpaceAction(scopedSpaceQueryStore, spaceId);
              if (result.ok) return { ok: true };
              return {
                ok: false,
                message: result.errorCode === CALL_NOT_ENDED
                  ? messages.calls.endFailed
                  : text.leaveFailed(result.errorCode),
              };
            },
          });
        },
      },
    );
  }

  return {
    label,
    entries,
    dialogs: pixel && buildingTarget !== null && buildingTarget.spaceId === spaceId
      ? <Suspense fallback={null}>
          <LazyBuildingPicker key={`${accountId}:${spaceId}`} accountId={accountId}
            spaceId={spaceId} spaceName={buildingTarget.name}
            onClose={() => setBuildingTarget(null)} />
        </Suspense>
      : null,
  };
}

/** A row, card or link that opens the shared Space menu; the primitive handles long press too. */
export function SpaceContextMenu({ accountId, spaceId, name, children, renderTarget, focusFallback, disabled }: {
  accountId: string;
  spaceId: string;
  name: string;
  children?: ReactNode;
  renderTarget?(props: HubContextMenuTargetProps): ReactNode;
  focusFallback?(): HTMLElement | null;
  disabled?: boolean;
}) {
  const menu = useSpaceMenu(accountId, spaceId, name);
  return (
    <>
      <HubContextMenu label={menu.label} items={menu.entries} disabled={disabled || menu.entries.length === 0}
        renderTarget={renderTarget} focusFallback={focusFallback}>
        {children}
      </HubContextMenu>
      {menu.dialogs}
    </>
  );
}

/** The dock's own menu layer, for skins that draw the target themselves. */
export function SpaceMenuLayer({ accountId, spaceId, name, position, anchor, onClose }: {
  accountId: string;
  spaceId: string;
  name: string;
  position: ContextMenuPosition;
  anchor: HTMLElement | null;
  onClose(): void;
}) {
  const menu = useSpaceMenu(accountId, spaceId, name);
  if (menu.entries.length === 0) return null;
  return (
    <>
      <HubContextMenuLayer label={menu.label} items={menu.entries} position={position}
        anchor={anchor} onClose={onClose} />
      {menu.dialogs}
    </>
  );
}
