import { useCallback, useEffect, useRef, useState } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { privateReports, resolveReport, type ReportRow } from "../../bridge/reportingBridge";
import {
  scopedSpaceModeration,
  type ScopedSpaceModeration,
} from "../../bridge/scopedModerationBridge";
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
import { useKnownMemberNames } from "../people/personName";
import { productRouter } from "../../app/router/router";
import { buildSpaceChannelRoute, productLocationState } from "../../app/router/routeDescriptors";
import { reportQueueStore } from "./reportQueueStore";
import "./reporting.css";

export function groupReports(rows: readonly ReportRow[]): ReportRow[][] {
  const groups = new Map<string, ReportRow[]>();
  for (const row of rows) {
    const key = `${row.state === 0 ? "open" : "closed"}:${row.targetAccount ?? "space"}`;
    const group = groups.get(key) ?? [];
    group.push(row);
    groups.set(key, group);
  }
  return [...groups.values()].sort((a, b) => Number(a[0].state !== 0) - Number(b[0].state !== 0));
}

export function ScopedReports({ spaceId }: { spaceId: string }) {
  const { messages, localeTag } = useI18n();
  const text = messages.reporting;
  const load = useCanonicalStore((s) => s.loadState);
  const ready =
    load.kind === "ready" && load.snapshot.account.state === "ready" ? load.snapshot.account : null;
  const account = ready?.accountId ?? "";
  const names = useKnownMemberNames();
  function personName(id: string | null): string {
    if (id === null) return text.reportSpace;
    if (id === account && ready?.profile?.displayName) return ready.profile.displayName;
    const contact = ready?.contacts.find((c) => c.accountId === id);
    return (
      (contact?.state === "accepted" ? contact.profile?.displayName : null) ||
      names.get(id) ||
      contact?.profile?.displayName ||
      text.unknownPerson
    );
  }
  function channelName(id: string | null): string {
    for (const entry of Object.values(scopedSpaceQueryStore.getState().entries)) {
      if (entry.kind === "channels" && entry.spaceId === spaceId) {
        const channel = entry.channels.find((c) => c.channelId === id);
        if (channel) return channel.name;
      }
    }
    return text.unknownChannel;
  }
  const [rows, setRows] = useState<ReportRow[]>([]);
  const [next, setNext] = useState<string | null>(null);
  const [error, setError] = useState(false);
  const [standing, setStanding] = useState<ScopedSpaceModeration | null>(null);
  const [binding, setBinding] = useState("");
  const generation = useRef(0);
  const flight = useRef<number | null>(null);
  const pages = useRef(1);
  const pending = useRef(false);
  const refresh = useCallback(
    async (cursor: string | null = null) => {
      const token = generation.current;
      if (!account) return;
      if (flight.current === token) {
        pending.current = true;
        return;
      }
      flight.current = token;
      try {
        const rights = await scopedSpaceModeration(spaceId);
        let collected: ReportRow[] = [];
        let after = cursor;
        for (let page = 0; page < (cursor ? 1 : pages.current); page++) {
          const result = await privateReports(account, spaceId, after);
          collected.push(...result.rows);
          after = result.nextCursor;
          if (after === null) break;
        }
        if (token !== generation.current) return;
        if (cursor) pages.current++;
        setStanding(rights);
        setRows((old) =>
          cursor
            ? [
                ...old,
                ...collected.filter(
                  (r) => !old.some((previous) => previous.reportId === r.reportId),
                ),
              ]
            : collected,
        );
        setNext(after);
        setError(false);
        setBinding(`${account}:${spaceId}`);
      } catch {
        if (token === generation.current) {
          setRows([]);
          setStanding(null);
          setError(true);
          setBinding(`${account}:${spaceId}`);
        }
      } finally {
        if (flight.current === token) {
          flight.current = null;
          if (pending.current) {
            pending.current = false;
            queueMicrotask(() => void refresh());
          }
        }
      }
    },
    [account, spaceId],
  );
  useEffect(() => {
    generation.current++;
    pages.current = 1;
    setRows([]);
    void fetchScopedSpaceMembers(scopedSpaceQueryStore, spaceId).catch(() => {});
    void refresh();
    let stop: (() => void) | undefined;
    let alive = true;
    void listenForInvalidations((event) => {
      if (event.accountId !== null && event.accountId !== account) return;
      if (
        event.full ||
        event.scopes.some(
          (s) => (s.kind === "space" || s.kind === "spaceChannel") && s.spaceId === spaceId,
        )
      ) {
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
  function terminal(row: ReportRow, state: 1 | 2) {
    void confirm({
      title: state === 1 ? text.dismiss : text.resolve,
      description: text.id + ": " + row.reportId.slice(0, 8),
      confirmLabel: state === 1 ? text.dismiss : text.resolve,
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
        action: { label: text.resolve, onAction: () => terminal(row, 2) },
      });
    }
  }
  function goToMessage(row: ReportRow) {
    if (!row.canOpenMessage || !row.channelId || !row.messageId) return;
    reportQueueStore.getState().close();
    void productRouter.navigate(buildSpaceChannelRoute(spaceId, row.channelId), {
      state: { ...productLocationState(account), jumpToOperationId: row.messageId },
    });
  }
  if (!account || binding !== `${account}:${spaceId}`) return null;
  if (!standing && !error) return null;
  return (
    <section className="report-queue" aria-label={text.reports} data-reports-queue="">
      {error ? (
        <p role="status">{text.error}</p>
      ) : rows.length === 0 ? (
        <p>{text.empty}</p>
      ) : (
        groupReports(rows).map((group) => (
          <section key={group[0].reportId} className="report-target-group">
            <div className="report-person">
              <HubAvatar
                seed={group[0].targetAccount ?? undefined}
                name={personName(group[0].targetAccount)}
                size="lg"
                standalone={false}
              />
              <strong dir="auto">{personName(group[0].targetAccount)}</strong>
              <small>{group.length}</small>
            </div>
            {group.map((row) => (
              <article className="report-row" key={row.reportId}>
                <div className="report-person">
                  <HubAvatar
                    seed={row.reporter}
                    name={personName(row.reporter)}
                    size="md"
                    standalone={false}
                  />
                  <span>
                    {text.filedBy}: <strong dir="auto">{personName(row.reporter)}</strong>
                  </span>
                </div>
                <div className="report-actions">
                  <strong>{text.reasons[row.reason - 1]}</strong>
                  <small>
                    {row.state === 2 ? text.resolved : row.state === 1 ? text.dismissed : text.open}
                  </small>
                </div>
                <small>
                  {new Date(row.createdAtMs).toLocaleString(localeTag)} · {text.id}:{" "}
                  {row.reportId.slice(0, 8)}
                </small>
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
                        {e.truncated && <small>{text.truncated}</small>}
                      </blockquote>
                    ))}
                  </div>
                )}
                {row.state === 0 && (
                  <div className="report-actions">
                    <HubButton variant="secondary" size="sm" onClick={() => terminal(row, 1)}>
                      {text.dismiss}
                    </HubButton>
                    <HubButton variant="primary" size="sm" onClick={() => terminal(row, 2)}>
                      {text.resolve}
                    </HubButton>
                    {row.messageId && standing?.canPurge && (
                      <HubButton variant="quiet" size="sm" onClick={() => void remove(row)}>
                        {messages.scopedSpaces.deleteMessage}
                      </HubButton>
                    )}
                    {row.targetAccount && standing?.canKick && (
                      <HubButton
                        variant="quiet"
                        size="sm"
                        onClick={() =>
                          moderate(
                            { kind: "kick", accountId: row.targetAccount! },
                            personName(row.targetAccount),
                            () =>
                              toast.show({
                                tone: "info",
                                title: text.resolve,
                                action: { label: text.resolve, onAction: () => terminal(row, 2) },
                              }),
                          )
                        }
                      >
                        {messages.scopedSpaces.removeMember}
                      </HubButton>
                    )}
                    {row.targetAccount && standing?.canBan && (
                      <HubButton
                        variant="quiet"
                        size="sm"
                        onClick={() =>
                          moderate(
                            { kind: "ban", accountId: row.targetAccount! },
                            personName(row.targetAccount),
                            () =>
                              toast.show({
                                tone: "info",
                                title: text.resolve,
                                action: { label: text.resolve, onAction: () => terminal(row, 2) },
                              }),
                          )
                        }
                      >
                        {messages.scopedSpaces.banMember}
                      </HubButton>
                    )}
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
