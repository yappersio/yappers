// The command palette (design-system 7.9, 10.17): a depth-1 dialog holding a
// combobox. The input keeps focus; the highlighted result is its active
// descendant. Results are grouped (actions, Spaces, channels, people,
// messages, places, appearance, devices, activity, settings), each group
// placed by its best match. An empty query shows Spaces in Latest activity order first,
// followed by recents and suggestions; no match shows "No matches" with the query. A
// highlighted Space row prepares its portal; Spaces and conversations
// travel with their portals; "Switch to <experience>" warms that pack while
// highlighted, then applies the picker model's card input and commits after
// the palette's exit, because the switch never runs under an open modal.
// Ctrl+K toggles it from anywhere
// (the shell's shortcut registry); Escape closes it through the layer
// stack. Opened from the title strip's search button, it grows out of the
// pill (M2). It lives in the product shell only (7.9): before an account is
// ready there is nothing to search.
//
// Focus: closing without running a row returns focus to what opened the
// palette. A row that navigates, travels or opens another layer keeps focus
// where that took it (the destination's heading or composer, the next
// dialog, which returns to the palette's opener in turn); a row that acts in
// place (mute, leave voice, switch experience), or whose destination is
// already on screen (nothing moved focus), returns it.
//
// The registry is built and ranked only while the palette is open; the
// last list stays frozen for the exit. The open frame paints first: its
// registry and Space suggestions are prepared by the deferred pass, and a
// later opening reuses the registry when the provider context has not changed.

import { LayoutGrid, Search } from "lucide-react";
import { useDeferredValue, useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { useNavigate } from "react-router";

import { useActivityStore } from "../../features/activity/activityStore";
import { deviceDisplayName } from "../../features/devices/deviceModel";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { leaseScopedSpacesDashboard } from "../../features/scopedSpaces/scopedSpacesDashboardQuery";
import { useSpaceImage } from "../../features/scopedSpaces/spaceImages";
import { SCOPED_SPACE_LIST_KEY, SCOPED_SPACES_DASHBOARD_KEY, scopedChannelsKey } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import {
  scopedSpaceQueryStore,
  useScopedSpaceQueries,
  useScopedSpaceQuery,
} from "../../features/scopedSpaces/scopedSpaceQueryStore";
import {
  joinScopedVoiceChannel,
  leaveScopedVoiceChannel,
  toggleScopedVoiceFlag,
} from "../../features/scopedSpaces/scopedVoiceActions";
import { scopedVoiceStore, useScopedVoiceStore } from "../../features/scopedSpaces/scopedVoiceStore";
import { useI18n } from "../../i18n/I18nProvider";
import { commitSwitch, warmExperience } from "../../shared/theme/experienceSwitch";
import { EXPERIENCE_IDS, type ExperienceId } from "../../shared/theme/experiences";
import { PALETTE_EXIT_MS, applyPickerInput, latchFor } from "../../shared/theme/experiencePickerModel";
import { useAppearance } from "../../shared/theme/useAppearance";
import { isImeKey } from "../../shared/ui/composite/sendMorphModel";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { layerStack } from "../../shared/ui/overlay/layerStack";
import { portalStore } from "../../shared/ui/portal/portalStore";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubKbd } from "../../shared/ui/primitive/HubKbd";
import { HubContextMenuLayer, type ContextMenuPosition } from "../../shared/ui/primitive/HubMenu";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { openWorkspaceLabel, openWorkspaceSource, workspaceSourceFromCommand } from "../../features/workspaces/openWorkspaceSource";
import { appearanceStore } from "../../state/appearance/appearanceStore";
import { canonicalStore, useCanonicalStore } from "../../state/canonical/canonicalStore";
import { utilityStore, useUtilityStore } from "../../state/utility/utilityStore";
import { useSwitcherItems } from "../shell/SwitcherHost";
import { switcherSpaceOrder } from "../shell/switcherModel";
import { openShortcutsDialog } from "../shell/ShortcutsDialog";
import { usePrepareSpace } from "../shell/usePortalPrepare";
import { usePeerTravel, useSpaceTravel } from "../shell/spaceTravel";
import { CommandResultIcon } from "./CommandResultIcon";
import { commandSpaceSuggestionOrder, emptyCommandGroups, type CommandDisplayGroup } from "./emptyCommandGroups";
import { executeCommandIntent, type CommandActions } from "./executeCommandIntent";
import { prepareCommandResults, rankCommandResults } from "./rank";
import { clearCommandRecents, readCommandRecents, recordCommandRecent } from "./recents";
import { buildCommandQueryProposals, buildCommandRegistry } from "./registry";
import type {
  CommandCopy,
  CommandGroup,
  CommandIntent,
  CommandProviderContext,
  CommandResult,
  CommandSpaceChannels,
} from "./types";
import { accountStorage } from "../../shared/storage/scopedStorage";

/** Rows that act in place: the palette returns focus to its opener after them. */
const IN_PLACE: ReadonlySet<CommandIntent["kind"]> = new Set(["leave-voice", "toggle-mute", "switch-experience"]);

let origin: WeakRef<HTMLElement> | null = null;
/** What had focus when the palette opened. */
let opener: WeakRef<HTMLElement> | null = null;

/** The empty list the open frame paints before the deferred registry arrives. */
const NO_RESULTS: readonly CommandResult[] = [];
const NO_GROUPS: [CommandDisplayGroup, CommandResult[]][] = [];

/**
 * Opens the palette, or closes it when it is open. `from` is the control it
 * grows out of (the search button), else it opens in place. Returns false when
 * another dialog holds the screen (the palette never stacks on a dialog).
 */
export function toggleCommandPalette(from: HTMLElement | null): boolean {
  const state = utilityStore.getState();
  if (state.command.status === "open") return state.closeCommand(state.command.sessionId);
  if (layerStack.modalDepth() > 0) return false;
  // Remember focus/morph targets without retaining their detached route trees after closing.
  origin = from === null ? null : new WeakRef(from);
  opener = document.activeElement instanceof HTMLElement ? new WeakRef(document.activeElement) : null;
  return state.openCommand({ kind: "command", target: { scope: "global" }, origin: "command-shortcut" });
}

function optionDomId(id: string): string {
  return `command-option-${id.replace(/[^A-Za-z0-9_-]/gu, "-")}`;
}

/** Commits the experience a palette row names, through the picker model's card input. */
function switchExperience(experience: ExperienceId): void {
  const { committed } = appearanceStore.getState();
  const current = { selection: committed.selection, schemePreference: committed.schemePreference };
  const next = applyPickerInput(current, { kind: "card", experience }, "settings", latchFor("settings", current));
  void commitSwitch({ selection: next.selection, schemePreference: next.schemePreference });
}

/** Reuses the Space photo owner and shared avatar at the existing command icon slot's size. */
function CommandSpaceAvatar({ spaceId, name, avatar }: Pick<ScopedSpaceSummary, "spaceId" | "name" | "avatar">) {
  const { url } = useSpaceImage(spaceId, avatar);
  return <HubAvatar name={name} image={url} size="md" standalone={false} />;
}

export function CommandSurface() {
  const { locale, messages, localeTag } = useI18n();
  const confirm = useConfirm();
  const navigate = useNavigate();
  const travel = useSpaceTravel();
  const peerTravel = usePeerTravel();
  const prepareSpace = usePrepareSpace();
  const command = useUtilityStore((state) => state.command);
  const open = command.status === "open";
  // The dialog commits with the default result list; the registry, ranking and
  // Space suggestions follow in React's deferred pass, so the opening frame
  // paints before they run.
  const deferredOpen = useDeferredValue(open);
  const registryReady = open && deferredOpen;
  const updateQuery = useUtilityStore((state) => state.updateCommandQuery);
  const selectResult = useUtilityStore((state) => state.selectCommandResult);
  const closeCommand = useUtilityStore((state) => state.closeCommand);
  const openInspector = useUtilityStore((state) => state.openInspector);
  const openModal = useUtilityStore((state) => state.openModal);
  const loadState = useCanonicalStore((state) => state.loadState);
  const recentActivity = useActivityStore((state) => state.recent.items);
  const providerActivity = useActivityStore((state) => state.recent.providerItems);
  const voiceChannel = useScopedVoiceStore((state) => state.voice?.channel ?? null);
  const { effective } = useAppearance();
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const [recentsRevision, setRecentsRevision] = useState(0);
  const [workspaceContext, setWorkspaceContext] = useState<{ result: CommandResult; position: ContextMenuPosition; anchor: HTMLElement | null } | null>(null);

  const account =
    loadState.kind === "ready" && loadState.snapshot.account.state === "ready" ? loadState.snapshot.account : null;
  const accountId = account?.accountId ?? "";
  const listEntry = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const spaces = useMemo(
    () => (listEntry?.kind === "spaceList" ? listEntry.spaces.filter((space) => space.isMember) : []),
    [listEntry],
  );
  const scopedAccountReady = listEntry?.kind === "spaceList";
  const dashboardEntry = useScopedSpaceQuery(registryReady ? accountId : "", SCOPED_SPACES_DASHBOARD_KEY);
  const suggestionSpaces = useMemo(
    () => (registryReady ? spaces.filter((space) => !space.archived) : []),
    [registryReady, spaces],
  );
  const switcher = useSwitcherItems({ accountId, spaces: suggestionSpaces, listStatus: "ready" });
  const suggestionOrder = useMemo(() => commandSpaceSuggestionOrder(
    suggestionSpaces, dashboardEntry?.kind === "spacesDashboard" ? dashboardEntry.spaces : [],
    switcherSpaceOrder(switcher.items).map((space) => space.spaceId), localeTag,
  ), [dashboardEntry, localeTag, suggestionSpaces, switcher.items]);
  const spacesById = useMemo(() => new Map(spaces.map((space) => [space.spaceId, space])), [spaces]);
  useEffect(() => {
    if (!open || !scopedAccountReady || accountId === "" || scopedSpaceQueryStore.getState().accountId !== accountId) return;
    return leaseScopedSpacesDashboard(scopedSpaceQueryStore);
  }, [accountId, open, scopedAccountReady]);
  const channelKeys = useMemo(() => spaces.map((space) => scopedChannelsKey(space.spaceId)), [spaces]);
  const channelEntries = useScopedSpaceQueries(accountId, channelKeys);
  const channels = useMemo(
    () =>
      spaces.flatMap((space, index): CommandSpaceChannels[] => {
        const entry = channelEntries[index];
        return entry?.kind === "channels" && entry.channels.length > 0
          ? [{ spaceId: space.spaceId, spaceName: space.name, channels: entry.channels }]
          : [];
      }),
    [channelEntries, spaces],
  );
  const experienceNames = useMemo(
    () =>
      Object.fromEntries(EXPERIENCE_IDS.map((id) => [id, messages.appearance.experiences[id].name])) as Record<
        ExperienceId,
        string
      >,
    [messages.appearance.experiences],
  );

  const copy: CommandCopy = messages.command;
  const providerContext = useMemo<CommandProviderContext>(
    () => ({
      sourceRevision: loadState.kind === "ready" ? loadState.snapshot.revision : -1,
      accountId: account?.accountId ?? null,
      contacts: account?.contacts ?? [],
      devices: account?.devices.items ?? [],
      deviceName: (device) =>
        deviceDisplayName(device, account?.devices.items ?? [], messages.devices),
      recentActivity: recentActivity ?? [],
      providerActivity: providerActivity ?? [],
      spaces: spaces.map((space) => ({ spaceId: space.spaceId, name: space.name })),
      channels,
      voice:
        voiceChannel === null
          ? null
          : { spaceId: voiceChannel.spaceId, channelId: voiceChannel.channelId, muted: voiceChannel.muted },
      appearance: { current: effective.experience, names: experienceNames },
    }),
    [account, channels, effective.experience, experienceNames, loadState, messages.devices, providerActivity, recentActivity, spaces, voiceChannel],
  );
  // Reuse one immutable result list across openings; any input change replaces
  // providerContext or copy, so a stale registry cannot survive it.
  const registryCache = useRef<{
    context: CommandProviderContext;
    copy: CommandCopy;
    results: readonly CommandResult[];
  } | null>(null);
  const liveRegistry = useMemo(() => {
    if (!registryReady) return null;
    const cached = registryCache.current;
    if (cached !== null && cached.context === providerContext && cached.copy === copy) return cached.results;
    const results = prepareCommandResults(buildCommandRegistry(providerContext, copy));
    registryCache.current = { context: providerContext, copy, results };
    return results;
  }, [copy, providerContext, registryReady]);
  const lastRegistry = useRef<readonly CommandResult[]>([]);
  if (liveRegistry !== null) lastRegistry.current = liveRegistry;
  const registry = liveRegistry ?? (open ? NO_RESULTS : lastRegistry.current);
  // The last session's query stays on screen while the dialog plays its exit.
  const lastQuery = useRef("");
  if (open) lastQuery.current = command.query;
  const query = lastQuery.current;
  const recents = useMemo(
    () => (account === null ? [] : readCommandRecents(accountStorage, account.accountId)),
    // Re-read after Clear recents and at every opening.
    [account, recentsRevision, open],
  );
  const proposals = useMemo(
    () => (registryReady ? buildCommandQueryProposals(providerContext, copy, query) : []),
    [copy, providerContext, query, registryReady],
  );
  // Empty Spaces follow Latest activity; typed groups still follow their best match.
  // The arrows walk the displayed order, and the last groups stay frozen for the exit.
  const lastGroups = useRef<[CommandDisplayGroup, CommandResult[]][]>([]);
  const groups = useMemo(() => {
    if (!open) return lastGroups.current;
    if (!registryReady) return NO_GROUPS;
    if (query.trim().length === 0) {
      lastGroups.current = emptyCommandGroups(registry, suggestionOrder, recents);
      return lastGroups.current;
    }
    const ranked = rankCommandResults([...proposals, ...registry], query, recents);
    const byGroup = new Map<CommandGroup, CommandResult[]>();
    for (const result of ranked) byGroup.set(result.group, [...(byGroup.get(result.group) ?? []), result]);
    lastGroups.current = [...byGroup.entries()];
    return lastGroups.current;
  }, [open, proposals, query, recents, registry, registryReady, suggestionOrder]);
  const results = useMemo(() => groups.flatMap(([, members]) => members), [groups]);
  const selectedId =
    open && results.some((result) => result.id === command.selectedResultId)
      ? command.selectedResultId
      : (results[0]?.id ?? null);

  useEffect(() => {
    if (command.status === "open" && command.selectedResultId !== selectedId) selectResult(command.sessionId, selectedId);
  }, [command, selectResult, selectedId]);

  // A highlighted Space row prepares its portal, and an experience row warms
  // its pack; the highlight stays in view.
  const selected = results.find((result) => result.id === selectedId) ?? null;
  useEffect(() => {
    if (!open || selected === null) return;
    if (selected.intent.kind === "open-space") prepareSpace(selected.intent.spaceId);
    if (selected.intent.kind === "switch-experience") warmExperience(selected.intent.experience);
    listRef.current
      ?.querySelector<HTMLElement>(`#${CSS.escape(optionDomId(selected.id))}`)
      ?.scrollIntoView({ block: "nearest" });
  }, [open, prepareSpace, selected]);

  // Whether the row running now was chosen from the keyboard (focus then moves into the destination).
  const viaKeyboard = useRef(false);
  const actions: CommandActions = {
    openSpace: (spaceId, channelId) =>
      travel({ spaceId, channelId: channelId ?? undefined, keyboard: viaKeyboard.current }),
    openConversation: (peerAccountId) => peerTravel({ peerAccountId, keyboard: viaKeyboard.current }),
    joinVoice: (spaceId, channelId) => {
      void joinScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore, spaceId, channelId);
      travel({ spaceId, channelId, keyboard: viaKeyboard.current });
    },
    leaveVoice: () => void leaveScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore),
    toggleMute: () => void toggleScopedVoiceFlag(scopedVoiceStore, scopedSpaceQueryStore, "mute"),
    switchExperience: (experience) => window.setTimeout(() => switchExperience(experience), PALETTE_EXIT_MS),
    openShortcuts: () => {
      const returnTo = opener?.deref() ?? null;
      window.setTimeout(() => openShortcutsDialog(returnTo), PALETTE_EXIT_MS);
    },
  };

  // Whether the row that closed the palette moved focus elsewhere (read once
  // its exit has played); every palette session starts without.
  const movedFocus = useRef(false);
  const sessionId = command.status === "open" ? command.sessionId : null;
  useEffect(() => {
    if (sessionId !== null) movedFocus.current = false;
  }, [sessionId]);

  /**
   * Focus returns to the opener unless a row moved it: a row whose action
   * left focus nowhere (the destination was already on screen) returns it
   * too, once no portal is running.
   */
  function returnFocus(): boolean {
    if (!movedFocus.current) return true;
    const active = document.activeElement;
    return (active === null || active === document.body) && portalStore.getState().phase === "idle";
  }

  function close() {
    setWorkspaceContext(null);
    movedFocus.current = false;
    if (command.status === "open") closeCommand(command.sessionId);
  }

  function move(delta: number | "first" | "last") {
    if (command.status !== "open" || results.length === 0) return;
    const current = results.findIndex((result) => result.id === selectedId);
    const next =
      delta === "first"
        ? 0
        : delta === "last"
          ? results.length - 1
          : current < 0
            ? 0
            : (current + delta + results.length) % results.length;
    selectResult(command.sessionId, results[next]!.id);
  }

  function run(result: CommandResult, keyboard: boolean) {
    viaKeyboard.current = keyboard;
    if (command.status !== "open" || account === null) {
      close();
      return;
    }
    if (result.safeRecentDestination) recordCommandRecent(accountStorage, account.accountId, result.id);
    movedFocus.current = !IN_PLACE.has(result.intent.kind);
    closeCommand(command.sessionId);
    executeCommandIntent(result.intent, account.accountId, navigate, openInspector, openModal, actions);
  }

  function sourceFor(result: CommandResult) {
    if (isMobileRuntime()) return null;
    const intent = result.intent;
    if ((intent.kind === "open-person" || intent.kind === "open-message") && !account?.contacts.some(contact => contact.accountId === intent.accountId && contact.state === "accepted")) return null;
    const type = intent.kind === "open-channel" ? channels.find(group => group.spaceId === intent.spaceId)?.channels.find(channel => channel.channelId === intent.channelId)?.channelType : undefined;
    return workspaceSourceFromCommand(intent, type);
  }
  function runInWorkspace(result: CommandResult) {
    const source = sourceFor(result);
    if (!source || command.status !== "open" || account === null) return;
    const outcome = openWorkspaceSource({ accountId: account.accountId, source, title: result.title, locale, navigate });
    if (outcome.status !== "opened") return;
    movedFocus.current = true;
    setWorkspaceContext(null);
    closeCommand(command.sessionId);
  }

  function onKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (isImeKey(event.nativeEvent)) return;
    if ((event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) && selected !== null && sourceFor(selected)) {
      event.preventDefault();
      const anchor = listRef.current?.querySelector<HTMLElement>(`#${CSS.escape(optionDomId(selected.id))}`) ?? inputRef.current;
      const rect = anchor?.getBoundingClientRect();
      if (rect) setWorkspaceContext({ result: selected, position: { x: rect.left, y: rect.bottom }, anchor: inputRef.current });
      return;
    }
    switch (event.key) {
      case "ArrowDown":
        event.preventDefault();
        move(1);
        return;
      case "ArrowUp":
        event.preventDefault();
        move(-1);
        return;
      case "PageDown":
        event.preventDefault();
        move(5);
        return;
      case "PageUp":
        event.preventDefault();
        move(-5);
        return;
      case "Enter":
        if (selected !== null) {
          event.preventDefault();
          run(selected, true);
        }
        return;
    }
  }

  const text = messages.command;
  const listId = "command-palette-results";
  // The action's slot is always there, so the footer never changes height;
  // unavailable, it is hidden and inert. Clearing moves focus back to the input.
  const canClear = account !== null && recents.length > 0 && query.length === 0;
  const footer = (
    <div data-scope="command" data-part="footer"
      className="hub-has-scope hub-scope-command hub-has-part hub-part-footer"
    >
      <span data-type="caption">{text.closeHint}</span>
      {selected !== null && sourceFor(selected) && <HubButton size="xs" variant="ghost" icon={<LayoutGrid size={15} aria-hidden="true" />} onClick={() => runInWorkspace(selected)}>{openWorkspaceLabel(locale)}</HubButton>}
      <span data-scope="command" data-part="footer-action" data-state={canClear ? undefined : "hidden"} inert={!canClear || undefined}
        className="hub-has-scope hub-scope-command hub-has-part hub-part-footer-action"
      >
        <HubButton
          size="xs"
          variant="ghost"
          onClick={() => {
            if (account === null) return;
            const accountId = account.accountId;
            void confirm({
              title: text.clearRecentsConfirmTitle,
              description: text.clearRecentsConfirmDescription,
              confirmLabel: text.clearRecents,
              tone: "danger",
              action: async () => {
                clearCommandRecents(accountStorage, accountId);
                setRecentsRevision((revision) => revision + 1);
                inputRef.current?.focus({ preventScroll: true });
                return { ok: true };
              },
              target: {
                key: `clear-command-recents:${accountId}`,
                isCurrent: () => {
                  const state = canonicalStore.getState().loadState;
                  return state.kind === "ready" && state.snapshot.account.state === "ready" &&
                    state.snapshot.account.accountId === accountId;
                },
              },
            });
          }}
        >
          {text.clearRecents}
        </HubButton>
      </span>
    </div>
  );

  return (
    <HubDialog
      open={open}
      onClose={close}
      title={text.label}
      size="md"
      closeLabel={messages.common.close}
      initialFocus={inputRef}
      morphFrom={open ? origin?.deref() ?? null : null}
      returnFocus={returnFocus}
      footer={footer}
      contentProps={{ "data-command-palette": "" }}
    >
      <div data-scope="command" data-part="input-row"
        className="hub-has-scope hub-scope-command hub-has-part hub-part-input-row"
      >
        <span data-scope="command" data-part="search-icon" aria-hidden="true"
          className="hub-has-scope hub-scope-command hub-has-part hub-part-search-icon"
        >
          <Search size={18} />
        </span>
        <input
          ref={inputRef}
          id="command-palette"
          data-scope="command"
          data-part="input"
          data-type="body"
          role="combobox"
          aria-label={text.label}
          aria-autocomplete="list"
          aria-expanded="true"
          aria-controls={listId}
          aria-activedescendant={selected === null ? undefined : optionDomId(selected.id)}
          autoComplete="off"
          spellCheck={false}
          placeholder={text.placeholder}
          value={query}
          onChange={(event) => {
            if (command.status === "open") updateQuery(command.sessionId, event.currentTarget.value);
          }}
          onKeyDown={onKeyDown}
          className="hub-has-scope hub-scope-command hub-has-part hub-part-input"
        />
        <span data-scope="command" data-part="kbd" aria-hidden="true"
          className="hub-has-scope hub-scope-command hub-has-part hub-part-kbd"
        >
          <HubKbd keys={[messages.shell.keys.ctrl, messages.shell.keys.names.k]} />
        </span>
      </div>
      <div ref={listRef} id={listId} role="listbox" aria-label={text.label} data-scope="command" data-part="results"
        className="hub-has-scope hub-scope-command hub-has-part hub-part-results"
      >
        {results.length === 0 ? (
          registryReady ? (
            <p data-scope="command" data-part="empty" data-type="caption" role="status"
              className="hub-has-scope hub-scope-command hub-has-part hub-part-empty"
            >
              {query.length === 0 ? text.emptyQuery : text.empty(query)}
            </p>
          ) : null
        ) : (
          groups.map(([group, members]) => {
            return (
              <div key={group} role="group" aria-labelledby={`command-group-${group}`} data-scope="command" data-part="group"
                className="hub-has-scope hub-scope-command hub-has-part hub-part-group"
              >
                <span id={`command-group-${group}`} data-scope="command" data-part="group-label" data-type="section-label"
                  className="hub-has-scope hub-scope-command hub-has-part hub-part-group-label"
                >
                  {text.groups[group]}
                </span>
                {members.map((result) => (
                  <div
                    key={result.id}
                    id={optionDomId(result.id)}
                    role="option"
                    aria-selected={result.id === selectedId}
                    data-scope="command"
                    data-part="item"
                    data-highlighted={result.id === selectedId ? "" : undefined}
                    onPointerDown={(event) => event.preventDefault()}
                    onPointerMove={() => {
                      if (command.status === "open" && result.id !== selectedId) selectResult(command.sessionId, result.id);
                    }}
                    onClick={(event) => run(result, event.detail === 0)}
                    onContextMenu={(event) => {
                      if (!sourceFor(result)) return;
                      event.preventDefault();
                      setWorkspaceContext({ result, position: { x: event.clientX, y: event.clientY }, anchor: inputRef.current });
                    }}
                    className="hub-has-scope hub-scope-command hub-has-part hub-part-item"
                  >
                    <span data-scope="command" data-part="item-icon" aria-hidden="true"
                      data-space={result.intent.kind === "open-space" ? "" : undefined}
                      className="hub-has-scope hub-scope-command hub-has-part hub-part-item-icon"
                    >
                      {result.intent.kind === "open-space" ? (
                        <CommandSpaceAvatar spaceId={result.intent.spaceId} name={result.title}
                          avatar={spacesById.get(result.intent.spaceId)?.avatar ?? null} />
                      ) : <CommandResultIcon icon={result.icon} gameIcon={result.gameIcon} />}
                    </span>
                    <span data-scope="command" data-part="item-text"
                      className="hub-has-scope hub-scope-command hub-has-part hub-part-item-text"
                    >
                      <span data-scope="command" data-part="item-title" data-type="nav-item" data-truncate="" data-user-text={result.userTitle === true ? "" : undefined}
                        className="hub-has-scope hub-scope-command hub-has-part hub-part-item-title"
                      >
                        {result.title}
                      </span>
                      {result.subtitle !== null && (
                        <span data-scope="command" data-part="item-subtitle" data-type="meta" data-truncate=""
                          className={
                            "hub-has-scope " +
                            "hub-scope-command " +
                            "hub-has-part " +
                            "hub-part-item-subtitle"
                          }
                        >
                          {result.subtitle}
                        </span>
                      )}
                    </span>
                  </div>
                ))}
              </div>
            );
          })
        )}
      </div>
      {open && workspaceContext !== null && sourceFor(workspaceContext.result) && <HubContextMenuLayer
        label={workspaceContext.result.title} position={workspaceContext.position} anchor={workspaceContext.anchor}
        items={[{ id: "open-workspace", label: openWorkspaceLabel(locale), icon: <LayoutGrid size={16} aria-hidden="true" />, onSelect: () => runInWorkspace(workspaceContext.result) }]}
        onClose={() => setWorkspaceContext(null)} />}
    </HubDialog>
  );
}
