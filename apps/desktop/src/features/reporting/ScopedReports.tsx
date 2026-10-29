import { scopedChannelsKey } from "../scopedSpaces/scopedSpaceQueryRuntime";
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
import { listenForInvalidations } from "../../bridge/stateEvents";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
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
import { reportInvalidationSpace } from "./reportPermissions";
import "./reporting.css";

export function groupReports(rows: readonly ReportRow[]): ReportRow[][] {
  const groups = new Map<string, ReportRow[]>();
  for (const row of rows) {
    const key = `${row.state === "open" ? "open" : "closed"}:${row.targetAccount ?? "space"}`;
    const group = groups.get(key) ?? [];
    group.push(row);
    groups.set(key, group);
  }
  return [...groups.values()].sort((a, b) => Number(a[0].state !== "open") - Number(b[0].state !== "open"));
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

export function ScopedReports({ spaceId, permissions }: { spaceId: string; permissions: readonly string[] }) {
  const { messages, localeTag } = useI18n();
  const text = messages.reporting;
  const stateLabel: Record<ReportState, string> = {
    open: text.open,
    delivered: text.sent,
    dismissed: text.dismissed,
    resolved: text.resolved,
  };
  const load = useCanonicalStore((s) => s.loadState);
  const ready =
    load.kind === "ready" && load.snapshot.account.state === "ready" ? load.snapshot.account : null;
  const account = ready?.accountId ?? "";
  const names = useKnownMemberNames();
  function personName(id: string | null): string {
    if (id === null) return text.reportSpace;
    if (id === account && ready?.profile?.displayName) return ready.profile.displayName;
    const contact = ready?.contacts.find((c) => c.accountId === id);
    return (contact ? contactKnownName(contact, names) : names.get(id)) || text.unknownPerson;
  }
  function channelName(id: string | null): string {
    const entry = scopedSpaceQueryStore.getState().entries[scopedChannelsKey(spaceId)];
    return (entry?.kind === "channels" ? entry.channels.find((c) => c.channelId === id)?.name : null)
      ?? text.unknownChannel;
  }
  const [{ rows, next, binding }, setPage] = useState({
    rows: [] as ReportRow[], next: null as string | null, binding: "",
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
        let collected: ReportRow[] = [];
        for (let page = 0; page < (cursor ? 1 : pages.current); page++) {
          const result = await privateReports(account, spaceId, after);
          collected.push(...result.rows);
          after = result.nextCursor;
          if (after === null) break;
        }
        if (token !== generation.current) return;
        if (cursor) pages.current++;
        setPage((old) => ({
          binding: `${account}:${spaceId}`, next: after,
          rows: cursor ? [...old.rows, ...collected.filter(
            (r) => !old.rows.some((previous) => previous.reportId === r.reportId),
          )] : collected,
        }));
      } catch {
        if (token === generation.current) {
          setPage({ rows: [], next: null, binding: `${account}:${spaceId}` });
          pending.current = NO_REPORT_REFRESH;
          toast.show({
            tone: "warning",
            title: text.error,
            dedupeKey: `report-queue-read:${account}:${spaceId}`,
          });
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
    [account, spaceId, text.error],
  );
  useEffect(() => {
    generation.current++;
    pages.current = 1;
    pending.current = NO_REPORT_REFRESH;
    setPage({ rows: [], next: null, binding: "" });
    void fetchScopedSpaceMembers(scopedSpaceQueryStore, spaceId).catch(() => {});
    void refresh();
    let stop: (() => void) | undefined;
    let alive = true;
    void listenForInvalidations((event) => {
      if (event.accountId !== null && event.accountId !== account) return;
      if (event.full || event.scopes.some((s) => reportInvalidationSpace(s) === spaceId)) {
        void refresh();
      }
    }).then((unlisten) => {
      if (alive) stop = unlisten;
      else unlisten();
    });
    const timer = setInterval(() => void refresh(), 60_000);
    return () => {
      alive = false;
      generation.current++;
      clearInterval(timer);
      stop?.();
    };
  }, [refresh, account, spaceId]);
  const confirm = useConfirm();
  const moderate = useScopedModeration(spaceId);
  function terminal(row: ReportRow, state: "dismissed" | "resolved") {
    void confirm({
      title: state === "dismissed" ? text.dismiss : text.resolve,
      description: row.targetAccount ? personName(row.targetAccount) : text.reasons[row.reason - 1],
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
  if (!account || binding !== `${account}:${spaceId}`) return null;
  return (
    <section className="report-queue" aria-label={text.reports} data-reports-queue="">
      {rows.length === 0 ? (
        <p>{text.empty}</p>
      ) : (
        groupReports(rows).map((group) => (
          <section key={group[0].reportId} className="report-target-group">
            <ReportPerson id={group[0].targetAccount} name={personName(group[0].targetAccount)}
              count={group.length} />
            {group.map((row) => (
              <article className="report-row" key={row.reportId}>
                <ReportPerson id={row.reporter} name={personName(row.reporter)}
                  prefix={`${text.filedBy}: `} />
                <div className="report-actions">
                  <strong>{text.reasons[row.reason - 1]}</strong>
                  <small>{stateLabel[row.state]}</small>
                </div>
                <small>{new Date(row.createdAtMs).toLocaleString(localeTag)}</small>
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
                          {text[e.check]} · {new Date(e.createdAtMs).toLocaleString(localeTag)}
                        </small>
                        <p dir="auto">{e.text}</p>
                      </blockquote>
                    ))}
                  </div>
                )}
                {row.state === "open" && (
                  <div className="report-actions">
                    <HubButton variant="secondary" size="sm" onClick={() => terminal(row, "dismissed")}>
                      {text.dismiss}
                    </HubButton>
                    <HubButton variant="primary" size="sm" onClick={() => terminal(row, "resolved")}>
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
                          personName(row.targetAccount), () => toast.show({
                            tone: "info", title: action.notice,
                            action: { label: text.resolve, onAction: () => terminal(row, "resolved") },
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
