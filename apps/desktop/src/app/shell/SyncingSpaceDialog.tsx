// A Space this device is still fetching is never a dead tile (0.0.1 test #75). Its tile, row or
// card opens this status dialog: the Space's name (its backup's), how it is getting on --
// syncing, waiting for an online member, or could not sync -- with when it was last tried and
// how many members can share it, and two actions: try again now, and leave it (confirmed). The
// same actions are the tile's context menu (`syncingSpaceMenuEntries`). The dialog is mounted
// once, by the switcher's host, and opened from anywhere through `openSyncingSpaceStatus`.

import { CloudOff, Hourglass, Info, LogOut, RotateCcw } from "lucide-react";
import { useEffect, useState } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import { commandErrorCode } from "../../bridge/commandErrors";
import {
  scopedRemoveSyncingSpace,
  scopedRetrySyncingSpace,
  type ScopedSyncingSpace,
} from "../../bridge/scopedSpacesBridge";
import { fetchScopedSpaceList } from "../../features/scopedSpaces/scopedSpaceQueries";
import { SCOPED_SPACE_LIST_KEY } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import {
  scopedSpaceQueryStore,
  useScopedSpaceQuery,
} from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import type { HubMenuEntry } from "../../shared/ui/primitive/menuModel";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { syncingSpaceDetails, syncingSpaceName } from "./syncingSpaceModel";

/** How often an open status refreshes its "last tried" time. */
const CLOCK_TICK_MS = 30_000;

interface StatusTarget {
  accountId: string;
  spaceId: string;
  origin: HTMLElement | DOMRect | null;
}

const statusStore = createStore<{ target: StatusTarget | null }>(() => ({ target: null }));

/** Opens the status of `spaceId`, a Space `accountId` is still fetching, growing from `origin`. */
export function openSyncingSpaceStatus(accountId: string, spaceId: string,
  origin: HTMLElement | DOMRect | null = null): void {
  statusStore.setState({ target: { accountId, spaceId, origin } });
}

function listedSyncing(spaceId: string): ScopedSyncingSpace | null {
  const entry = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
  return entry?.kind === "spaceList"
    ? (entry.syncing.find((space) => space.spaceId === spaceId) ?? null)
    : null;
}

/** Try again and leave, for a Space being fetched: what its menu and its status dialog do. */
export function useSyncingSpaceActions() {
  const { messages } = useI18n();
  const text = messages.shell.syncingSpace;
  const confirm = useConfirm();

  async function retry(spaceId: string): Promise<void> {
    try {
      await scopedRetrySyncingSpace(spaceId);
      toast.show({ tone: "info", title: text.retrying, duration: 2_500,
        dedupeKey: `syncing-space:retry:${spaceId}` });
      void fetchScopedSpaceList(scopedSpaceQueryStore);
    } catch (error) {
      toast.show({ tone: "warning", title: text.retryFailed(commandErrorCode(error)),
        dedupeKey: `syncing-space:retry:${spaceId}` });
    }
  }

  async function leave(spaceId: string, name: string): Promise<boolean> {
    const result = await confirm({
      title: text.leaveTitle(name),
      description: text.leaveDetail,
      confirmLabel: messages.shell.switcher.leaveSpace,
      tone: "danger",
      target: { key: `syncing-space:${spaceId}`, isCurrent: () => listedSyncing(spaceId) !== null },
      action: async () => {
        try {
          await scopedRemoveSyncingSpace(spaceId);
          await fetchScopedSpaceList(scopedSpaceQueryStore);
          return { ok: true };
        } catch (error) {
          return { ok: false, message: text.leaveFailed(commandErrorCode(error)) };
        }
      },
    });
    if (result.status !== "confirmed") return false;
    toast.show({ tone: "positive", title: text.left, duration: 3_000 });
    return true;
  }

  /** The context menu of a Space being fetched: its status, try again, leave. */
  function menuEntries(accountId: string, spaceId: string, name: string,
    origin: HTMLElement | null = null): HubMenuEntry[] {
    return [
      { id: "status", label: text.status, icon: <Info size={14} aria-hidden="true" />,
        onSelect: () => openSyncingSpaceStatus(accountId, spaceId, origin) },
      { id: "retry", label: text.retry, icon: <RotateCcw size={14} aria-hidden="true" />,
        onSelect: () => void retry(spaceId) },
      { kind: "separator", id: "separator" },
      { id: "leave", label: messages.shell.switcher.leaveSpace, tone: "danger",
        icon: <LogOut size={14} aria-hidden="true" />, onSelect: () => void leave(spaceId, name) },
    ];
  }

  return { retry, leave, menuEntries };
}

/** The open status, if any; mounted once by the switcher's host. */
export function SyncingSpaceDialog({ accountId }: { accountId: string }) {
  const target = useStore(statusStore, (state) => state.target);
  const current = target !== null && target.accountId === accountId ? target : null;
  const list = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const entry = current === null || list?.kind !== "spaceList" ? null
    : (list.syncing.find((space) => space.spaceId === current.spaceId) ?? null);
  // The Space arrived or left: its status has nothing more to say.
  useEffect(() => {
    if (target !== null && entry === null && list?.kind === "spaceList") statusStore.setState({ target: null });
  }, [entry, list, target]);
  if (current === null || entry === null) return null;
  return <SyncingSpaceStatus entry={entry} origin={current.origin}
    onClose={() => statusStore.setState({ target: null })} />;
}

function SyncingSpaceStatus({ entry, origin, onClose }: {
  entry: ScopedSyncingSpace;
  origin: HTMLElement | DOMRect | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const name = syncingSpaceName(entry, messages.shell.switcher.syncingSpace);
  return (
    <HubDialog open onClose={onClose} size="sm" mobilePresentation="compact" morphFrom={origin}
      closeLabel={messages.common.close} title={<span data-user-text="">{name}</span>}
      footer={<SyncingSpaceActions entry={entry} name={name} onLeft={onClose} />}
    >
      <SyncingSpaceSummary entry={entry} />
    </HubDialog>
  );
}

/** The wall clock, read again every `CLOCK_TICK_MS` while mounted. */
function useClock(): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), CLOCK_TICK_MS);
    return () => window.clearInterval(timer);
  }, []);
  return now;
}

/** How a Space being fetched is getting on: its state, what that means, when it was last tried and who can share it. */
export function SyncingSpaceSummary({ entry }: { entry: ScopedSyncingSpace }) {
  const { messages, localeTag } = useI18n();
  const text = messages.shell.syncingSpace;
  const details = syncingSpaceDetails(entry, useClock(), localeTag, text);
  const icon = entry.state === "connecting" ? <HubSpinner size={16} />
    : entry.state === "noPeerReachable" ? <Hourglass size={16} aria-hidden="true" />
      : <CloudOff size={16} aria-hidden="true" />;
  return (
    <div data-scope="syncing-space" data-part="root" data-state={entry.state}
      className="hub-has-scope hub-scope-syncing-space hub-has-part hub-part-root"
    >
      <p data-scope="syncing-space" data-part="state" data-type="row-title"
        className="hub-has-scope hub-scope-syncing-space hub-has-part hub-part-state"
      >
        {icon}
        <span>{text.state[entry.state]}</span>
      </p>
      <p data-scope="syncing-space" data-part="explain" data-type="body"
        className="hub-has-scope hub-scope-syncing-space hub-has-part hub-part-explain"
      >
        {text.explain[entry.state]}
      </p>
      {details.length > 0 && (
        <ul data-scope="syncing-space" data-part="details"
          className="hub-has-scope hub-scope-syncing-space hub-has-part hub-part-details"
        >
          {details.map((detail) => <li key={detail} data-type="caption">{detail}</li>)}
        </ul>
      )}
    </div>
  );
}

/** Leave (confirmed) and try again, for a Space being fetched; `onLeft` once it is left. */
export function SyncingSpaceActions({ entry, name, onLeft }: {
  entry: ScopedSyncingSpace;
  name: string;
  onLeft?(): void;
}) {
  const { messages } = useI18n();
  const actions = useSyncingSpaceActions();
  const [retrying, setRetrying] = useState(false);

  async function retry() {
    setRetrying(true);
    await actions.retry(entry.spaceId);
    setRetrying(false);
  }

  return (
    <>
      <HubButton type="button" variant="danger" size="sm" icon={<LogOut />}
        onClick={() => void actions.leave(entry.spaceId, name).then((left) => { if (left) onLeft?.(); })}>
        {messages.shell.switcher.leaveSpace}
      </HubButton>
      <HubButton type="button" variant="primary" size="sm" icon={<RotateCcw />} busy={retrying}
        disabled={entry.state === "connecting"} onClick={() => void retry()}>
        {messages.shell.syncingSpace.retry}
      </HubButton>
    </>
  );
}
