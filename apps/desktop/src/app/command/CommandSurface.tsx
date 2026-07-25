import { Search } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import type { NavigateFunction } from "react-router";

import { useActivityStore } from "../../features/activity/activityStore";
import { useI18n } from "../../i18n/I18nProvider";
import { GlassSurface } from "../../shared/ui/material/Surfaces";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import {
  utilityStore,
  useUtilityStore,
} from "../../state/utility/utilityStore";
import { CommandResultIcon } from "./CommandResultIcon";
import { executeCommandIntent } from "./executeCommandIntent";
import {
  buildCommandQueryProposals,
  buildCommandRegistry,
} from "./registry";
import { rankCommandResults } from "./rank";
import {
  readCommandRecents,
  recordCommandRecent,
  clearCommandRecents,
} from "./recents";
import type {
  CommandCopy,
  CommandGroup,
  CommandResult,
} from "./types";

const groupOrder: readonly CommandGroup[] = [
  "actions",
  "people",
  "messages",
  "devices",
  "activity",
  "places",
  "settings",
];

export function CommandSurface({
  navigate,
}: {
  navigate: NavigateFunction;
}) {
  const { messages } = useI18n();
  const command = useUtilityStore((state) => state.command);
  const updateQuery = useUtilityStore((state) => state.updateCommandQuery);
  const selectResult = useUtilityStore((state) => state.selectCommandResult);
  const closeCommand = useUtilityStore((state) => state.closeCommand);
  const openInspector = useUtilityStore((state) => state.openInspector);
  const openModal = useUtilityStore((state) => state.openModal);
  const loadState = useCanonicalStore((state) => state.loadState);
  const recentActivity = useActivityStore((state) => state.recent.items);
  const providerActivity = useActivityStore(
    (state) => state.recent.providerItems,
  );
  const returnFocusRef = useRef<HTMLElement | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const [recentsRevision, setRecentsRevision] = useState(0);

  useEffect(() => {
    function shortcut(event: KeyboardEvent) {
      if (event.key === "Escape") {
        const state = utilityStore.getState();
        if (state.command.status === "open") {
          event.preventDefault();
          event.stopPropagation();
          state.closeCommand(state.command.sessionId);
          restoreFocus(returnFocusRef.current);
        }
        return;
      }
      if (!(event.ctrlKey || event.metaKey) || event.key.toLowerCase() !== "k") {
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      const state = utilityStore.getState();
      if (state.command.status === "open") {
        state.closeCommand(state.command.sessionId);
        restoreFocus(returnFocusRef.current);
        return;
      }
      const active =
        document.activeElement instanceof HTMLElement
          ? document.activeElement
          : null;
      if (
        state.openCommand({
          kind: "command",
          target: { scope: "global" },
          origin: "command-shortcut",
        })
      ) {
        returnFocusRef.current = active;
      }
    }
    window.addEventListener("keydown", shortcut, true);
    return () => window.removeEventListener("keydown", shortcut, true);
  }, []);

  useEffect(() => {
    if (command.status !== "open") return;
    if (document.activeElement instanceof HTMLElement) {
      returnFocusRef.current = document.activeElement;
    }
    inputRef.current?.focus({ preventScroll: true });
  }, [command.status, command.status === "open" ? command.sessionId : 0]);

  const account =
    loadState.kind === "ready" && loadState.snapshot.account.state === "ready"
      ? loadState.snapshot.account
      : null;
  const copy: CommandCopy = messages.command;
  const providerContext = useMemo(
    () => ({
      mode:
        account === null
          ? ("recovery" as const)
          : account.backupPending
            ? ("backup-pending" as const)
            : ("ready" as const),
      sourceRevision:
        loadState.kind === "ready" ? loadState.snapshot.revision : -1,
      accountId: account?.accountId ?? null,
      contacts: account?.contacts ?? [],
      devices: account?.devices.items ?? [],
      recentActivity: recentActivity ?? [],
      providerActivity: providerActivity ?? [],
    }),
    [account, loadState, providerActivity, recentActivity],
  );
  const registry = useMemo(
    () => buildCommandRegistry(providerContext, copy),
    [copy, providerContext],
  );
  const query = command.status === "open" ? command.query : "";
  const recents = useMemo(
    () =>
      account === null
        ? []
        : readCommandRecents(window.localStorage, account.accountId),
    [account, recentsRevision],
  );
  const queryProposals = useMemo(
    () => buildCommandQueryProposals(providerContext, copy, query),
    [copy, providerContext, query],
  );
  const results = useMemo(
    () =>
      rankCommandResults(
        [...queryProposals, ...registry],
        query,
        recents,
      ),
    [query, queryProposals, recents, registry],
  );
  const selectedId =
    command.status === "open" &&
    results.some((result) => result.id === command.selectedResultId)
      ? command.selectedResultId
      : results[0]?.id ?? null;

  useEffect(() => {
    if (
      command.status === "open" &&
      command.selectedResultId !== selectedId
    ) {
      selectResult(command.sessionId, selectedId);
    }
  }, [command, selectResult, selectedId]);

  if (command.status !== "open") return null;
  const sessionId = command.sessionId;
  const currentAccount = account;

  function close() {
    closeCommand(sessionId);
    restoreFocus(returnFocusRef.current);
  }

  function moveSelection(delta: number) {
    if (results.length === 0) return;
    const current = results.findIndex((result) => result.id === selectedId);
    const next =
      current < 0
        ? 0
        : (current + delta + results.length) % results.length;
    selectResult(sessionId, results[next]!.id);
  }

  function run(result: CommandResult) {
    if (currentAccount === null) {
      close();
      return;
    }
    if (result.safeRecentDestination) {
      recordCommandRecent(
        window.localStorage,
        currentAccount.accountId,
        result.id,
      );
    }
    closeCommand(sessionId);
    executeCommandIntent(
      result.intent,
      currentAccount.accountId,
      navigate,
      openInspector,
      openModal,
    );
  }

  return (
    <div className="command-backdrop" data-command-open="">
      <GlassSurface
        as="section"
        id="command-lens"
        material="floating"
        className="command-lens"
        role="dialog"
        aria-modal="true"
        aria-label={messages.command.label}
      >
        <label className="command-query">
          <Search aria-hidden="true" size={20} />
          <span className="hub-visually-hidden">{messages.command.label}</span>
          <input
            ref={inputRef}
            role="combobox"
            aria-autocomplete="list"
            aria-expanded="true"
            aria-controls="command-results"
            aria-activedescendant={
              selectedId === null ? undefined : optionDomId(selectedId)
            }
            autoComplete="off"
            spellCheck={false}
            placeholder={messages.command.placeholder}
            value={command.query}
            onChange={(event) =>
              updateQuery(sessionId, event.currentTarget.value)
            }
            onKeyDown={(event) => {
              if (event.key === "ArrowDown") {
                event.preventDefault();
                moveSelection(1);
              } else if (event.key === "ArrowUp") {
                event.preventDefault();
                moveSelection(-1);
              } else if (event.key === "Enter") {
                const selected = results.find(
                  (result) => result.id === selectedId,
                );
                if (selected !== undefined) {
                  event.preventDefault();
                  run(selected);
                }
              } else if (event.key === "Escape") {
                event.preventDefault();
                event.stopPropagation();
                close();
              }
            }}
          />
          <kbd>{messages.command.shortcut}</kbd>
        </label>
        <div
          id="command-results"
          className="command-results"
          role="listbox"
          aria-label={messages.command.label}
        >
          {results.length === 0 ? (
            <p className="command-empty" role="status">
              {query.length === 0
                ? messages.command.emptyQuery
                : messages.command.empty(query)}
            </p>
          ) : (
            groupOrder.map((group) => {
              const groupResults = results.filter(
                (result) => result.group === group,
              );
              if (groupResults.length === 0) return null;
              return (
                <div
                  className="command-group"
                  role="group"
                  aria-label={messages.command.groups[group]}
                  key={group}
                >
                  <span className="command-group-label">
                    {messages.command.groups[group]}
                  </span>
                  {groupResults.map((result) => (
                    <button
                      id={optionDomId(result.id)}
                      className="command-result"
                      role="option"
                      aria-selected={result.id === selectedId}
                      aria-posinset={
                        results.findIndex(
                          (candidate) => candidate.id === result.id,
                        ) + 1
                      }
                      aria-setsize={results.length}
                      type="button"
                      key={result.id}
                      onPointerMove={() =>
                        selectResult(sessionId, result.id)
                      }
                      onClick={() => run(result)}
                    >
                      <CommandResultIcon icon={result.icon} />
                      <span>
                        <strong>{result.title}</strong>
                        {result.subtitle !== null && (
                          <small>{result.subtitle}</small>
                        )}
                      </span>
                      {result.id === selectedId && (
                        <span className="hub-visually-hidden">
                          {messages.command.selected}
                        </span>
                      )}
                    </button>
                  ))}
                </div>
              );
            })
          )}
        </div>
        <footer>
          <span>{messages.command.closeHint}</span>
          {currentAccount !== null && recents.length > 0 && (
            <button
              type="button"
              onClick={() => {
                clearCommandRecents(
                  window.localStorage,
                  currentAccount.accountId,
                );
                setRecentsRevision((revision) => revision + 1);
              }}
            >
              {messages.command.clearRecents}
            </button>
          )}
        </footer>
      </GlassSurface>
    </div>
  );
}

function optionDomId(id: string): string {
  return `command-option-${id.replace(/[^A-Za-z0-9_-]/gu, "-")}`;
}

function restoreFocus(target: HTMLElement | null) {
  window.setTimeout(() => {
    if (target?.isConnected) {
      target.focus({ preventScroll: true });
      return;
    }
    document
      .querySelector<HTMLElement>("[data-route-focus-fallback]")
      ?.focus({ preventScroll: true });
  }, 0);
}
