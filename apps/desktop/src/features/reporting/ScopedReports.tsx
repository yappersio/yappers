import { SCOPED_SPACE_LIST_KEY, scopedChannelsKey } from "../scopedSpaces/scopedSpaceQueryRuntime";
import {
  NO_REPORT_REFRESH,
  nextReportRefresh,
  queuedReportRefresh,
  type ReportState,
} from "./reportModel";
import { useCallback, useEffect, useRef, useState } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { privateReports, resolveReport, type ReportRow } from "../../bridge/reportingBridge";
import { scopedDeleteMessage } from "../../bridge/scopedMessagesBridge";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { toast } from "../../shared/ui/overlay/toast";
import { useScopedModeration } from "../scopedSpaces/ScopedModerationDialog";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import {
  fetchScopedSpaceChannels,
  fetchScopedSpaceMembers,
} from "../scopedSpaces/scopedSpaceQueries";
import { contactKnownName, useKnownMemberNames } from "../people/personName";
import { productRouter } from "../../app/router/router";
import { buildSpaceChannelRoute, productLocationState } from "../../app/router/routeDescriptors";
import { reportStore } from "./reportStore";
import { onReportChanges } from "./reportPermissions";
import "./reporting.css";

export function groupReports(rows: readonly ReportRow[]): ReportRow[][] {
  const groups = new Map<string, ReportRow[]>();
  for (const row of rows) {
    const key = `${row.state === "open" ? "open" : "closed"}:${row.targetAccount ?? "space"}`;
    const group = groups.get(key) ?? [];
    group.push(row);
    groups.set(key, group);
  }
  const closed = (group: ReportRow[]) => Number(group[0].state !== "open");
  return [...groups.values()].sort((a, b) => closed(a) - closed(b));
}

/** One name per account for report rows and sheets. */
export function usePersonName(): (id: string) => string {
  const { messages } = useI18n();
  const load = useCanonicalStore((s) => s.loadState);
  const ready =
    load.kind === "ready" && load.snapshot.account.state === "ready" ? load.snapshot.account : null;
  const names = useKnownMemberNames();
  const unknown = messages.reporting.unknownPerson;
  return useCallback((id: string) => {
    if (id === ready?.accountId && ready.profile?.displayName) return ready.profile.displayName;
    const contact = ready?.contacts.find((c) => c.accountId === id);
    return (contact ? contactKnownName(contact, names) : names.get(id)) || unknown;
  }, [ready, names, unknown]);
}

function ReportPerson({ id, name, prefix, count }: {
  id: string | null; name: string; prefix?: string; count?: number;
}) {
  return <div className="report-person">
    <HubAvatar seed={id ?? undefined} name={name} size={count === undefined ? "md" : "lg"}
      standalone={false} />
    <span>{prefix}<strong dir="auto">{name}</strong></span>
    {count !== undefined && <small>{count}</small>}
  </div>;
}

export function ScopedReports({ spaceId, permissions }: {
  spaceId: string; permissions: readonly string[];
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.reporting;
  const stateLabel: Record<ReportState, string> = {
    open: text.open,
    delivered: text.sent,
    dismissed: text.dismissed,
    resolved: text.resolved,
  };
  const load = useCanonicalStore((s) => s.loadState);
  const account =
    load.kind === "ready" && load.snapshot.account.state === "ready"
      ? load.snapshot.account.accountId : "";
  const personName = usePersonName();
  function targetName(id: string | null): string {
    if (id !== null) return personName(id);
    const list = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
    const spaces = list?.kind === "spaceList" ? list.spaces : [];
    return spaces.find((s) => s.spaceId === spaceId)?.name || text.thisSpace;
  }
  function channelName(id: string | null): string {
    const entry = scopedSpaceQueryStore.getState().entries[scopedChannelsKey(spaceId)];
    const channels = entry?.kind === "channels" ? entry.channels : [];
    return channels.find((c) => c.channelId === id)?.name ?? text.unknownChannel;
  }
  const [{ rows, next, binding, failed }, setPage] = useState({
    rows: [] as ReportRow[], next: null as string | null, binding: "", failed: false,
  });
  const generation = useRef(0);
  const flight = useRef<number | null>(null);
  const pages = useRef(1);
  const pending = useRef(NO_REPORT_REFRESH);
  const refresh = useCallback(
    async (cursor: string | null = null) => {
      const token = generation.current;
      if (!account) return;
      if (flight.current === token) {
        pending.current = queuedReportRefresh(pending.current, cursor);
        return;
      }
      flight.current = token;
      let after = cursor;
      try {
        const collected: ReportRow[] = [];
        for (let page = 0; page < (cursor ? 1 : pages.current); page++) {
          const result = await privateReports(account, spaceId, after);
          collected.push(...result.rows);
          after = result.nextCursor;
          if (after === null) break;
        }
        if (token !== generation.current) return;
        if (cursor) pages.current++;
        setPage((old) => ({
          binding: `${account}:${spaceId}`, next: after, failed: false,
          rows: cursor ? [...old.rows, ...collected.filter(
            (r) => !old.rows.some((previous) => previous.reportId === r.reportId),
          )] : collected,
        }));
      } catch {
        // Keep what was read; the callout offers another read.
        if (token === generation.current) {
          setPage((old) => ({ ...old, binding: `${account}:${spaceId}`, failed: true }));
          pending.current = NO_REPORT_REFRESH;
        }
      } finally {
        if (flight.current === token && token === generation.current) {
          flight.current = null;
          const [cursor, remaining] = nextReportRefresh(pending.current, after);
          pending.current = remaining;
          if (cursor !== false) queueMicrotask(() => void refresh(cursor));
        }
      }
    },
    [account, spaceId],
  );
  useEffect(() => {
    generation.current++;
    pages.current = 1;
    pending.current = NO_REPORT_REFRESH;
    setPage({ rows: [], next: null, binding: "", failed: false });
    void fetchScopedSpaceMembers(scopedSpaceQueryStore, spaceId).catch(() => {});
    void refresh();
    const stop = onReportChanges(account, spaceId, () => void refresh());
    const timer = setInterval(() => void refresh(), 60_000);
    return () => {
      generation.current++;
      clearInterval(timer);
      stop();
    };
  }, [refresh, account, spaceId]);
  const confirm = useConfirm();
  const moderate = useScopedModeration(spaceId);
  function terminal(row: ReportRow, state: "dismissed" | "resolved") {
    void confirm({
      title: state === "dismissed" ? text.dismiss : text.resolve,
      description: targetName(row.targetAccount),
      confirmLabel: state === "dismissed" ? text.dismiss : text.resolve,
      tone: "neutral",
      action: async () => {
        try {
          await resolveReport(spaceId, row.reportId, state);
          void refresh();
          return { ok: true };
        } catch {
          return { ok: false, message: text.error };
        }
      },
    });
  }
  async function remove(row: ReportRow) {
    await fetchScopedSpaceChannels(scopedSpaceQueryStore, spaceId).catch(() => {});
    const answer = await confirm({
      title: messages.scopedSpaces.deleteMessageTitle,
      description: messages.scopedSpaces.deleteMessageDetail(channelName(row.channelId)),
      confirmLabel: messages.scopedSpaces.deleteMessage,
      tone: "danger",
      action: async () => {
        if (!row.channelId || !row.messageId) return { ok: false, message: text.error };
        try {
          await scopedDeleteMessage(spaceId, row.channelId, row.messageId);
          return { ok: true };
        } catch {
          return { ok: false, message: text.error };
        }
      },
    });
    if (answer.status === "confirmed") {
      toast.show({
        tone: "positive",
        title: text.messageDeleted,
        action: { label: text.resolve, onAction: () => terminal(row, "resolved") },
      });
    }
  }
  function goToMessage(row: ReportRow) {
    if (!row.canOpenMessage || !row.channelId || !row.messageId) return;
    reportStore.getState().close();
    void productRouter.navigate(buildSpaceChannelRoute(spaceId, row.channelId), {
      state: { ...productLocationState(account), jumpToOperationId: row.messageId },
    });
  }
  if (!account) return null;
  if (binding !== `${account}:${spaceId}`) {
    return <HubSpinner size={20} label={messages.common.loading} />;
  }
  const time = (ms: number) => new Date(ms).toLocaleString(localeTag);
  return (
    <section className="report-queue" aria-label={text.reports} data-reports-queue="">
      {failed && (
        <HubCallout tone="warning" title={text.error} actions={
          <HubButton variant="secondary" size="sm" onClick={() => void refresh()}>
            {messages.common.retry}
          </HubButton>
        } />
      )}
      {rows.length === 0 && !failed ? (
        <p>{text.empty}</p>
      ) : (
        groupReports(rows).map((group) => (
          <section key={group[0].reportId} className="report-target-group">
            <ReportPerson id={group[0].targetAccount} name={targetName(group[0].targetAccount)}
              count={group.length} />
            {group.map((row) => (
              <article className="report-row" key={row.reportId}>
                <ReportPerson id={row.reporter} name={personName(row.reporter)}
                  prefix={`${text.filedBy}: `} />
                <div className="report-actions">
                  <strong>{text.reasons[row.reason - 1]}</strong>
                  <small>{stateLabel[row.state]}</small>
                </div>
                <small>{time(row.createdAtMs)}</small>
                {row.canOpenMessage && (
                  <HubButton variant="link" size="sm" onClick={() => goToMessage(row)}>
                    {text.goToMessage}
                  </HubButton>
                )}
                {row.note && <p dir="auto">{row.note}</p>}
                {row.evidence.length > 0 && (
                  <div className="report-evidence">
                    {row.evidence.map((e) => (
                      <blockquote key={e.messageId}>
                        <small>
                          <strong dir="auto">{personName(e.authorId)}</strong>
                          {` · ${text[e.check]} · ${time(e.createdAtMs)}`}
                        </small>
                        <p dir="auto">{e.text}</p>
                      </blockquote>
                    ))}
                  </div>
                )}
                {row.state === "open" && (
                  <div className="report-actions">
                    <HubButton variant="secondary" size="sm"
                      onClick={() => terminal(row, "dismissed")}>
                      {text.dismiss}
                    </HubButton>
                    <HubButton variant="primary" size="sm"
                      onClick={() => terminal(row, "resolved")}>
                      {text.resolve}
                    </HubButton>
                    {row.canOpenMessage && permissions.includes("delete_others_messages") && (
                      <HubButton variant="quiet" size="sm" onClick={() => void remove(row)}>
                        {messages.scopedSpaces.deleteMessage}
                      </HubButton>
                    )}
                    {row.targetAccount && ([
                      { kind: "kick", allowed: permissions.includes("kick"),
                        label: messages.scopedSpaces.removeMember, notice: text.memberKicked },
                      { kind: "ban", allowed: permissions.includes("ban"),
                        label: messages.scopedSpaces.banMember, notice: text.memberBanned },
                    ] as const).filter((action) => action.allowed).map((action) => (
                      <HubButton key={action.kind} variant="quiet" size="sm" onClick={() =>
                        moderate({ kind: action.kind, accountId: row.targetAccount! },
                          targetName(row.targetAccount), () => toast.show({
                            tone: "info", title: action.notice,
                            action: {
                              label: text.resolve, onAction: () => terminal(row, "resolved"),
                            },
                          }))
                      }>{action.label}</HubButton>
                    ))}
                  </div>
                )}
              </article>
            ))}
          </section>
        ))
      )}
      {next && (
        <HubButton variant="secondary" onClick={() => void refresh(next)}>
          {text.more}
        </HubButton>
      )}
    </section>
  );
}
