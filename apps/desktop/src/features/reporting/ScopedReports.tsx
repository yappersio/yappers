import { useCallback, useEffect, useRef, useState } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { privateReports, resolveReport, type ReportRow } from "../../bridge/reportingBridge";
import { scopedSpaceModeration, type ScopedSpaceModeration } from "../../bridge/scopedModerationBridge";
import { scopedDeleteMessage } from "../../bridge/scopedMessagesBridge";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { useScopedModeration } from "../scopedSpaces/ScopedModerationDialog";
import { toast } from "../../shared/ui/overlay/toast";
import "./reporting.css";
export function ScopedReports({spaceId}: {spaceId:string}) {
  const {messages,localeTag} = useI18n(), text = messages.reporting;
  const account = useCanonicalStore((s) => s.loadState.kind === "ready" && s.loadState.snapshot.account.state === "ready" ? s.loadState.snapshot.account.accountId : "");
  const [rows,setRows] = useState<ReportRow[]>([]), [next,setNext] = useState<string|null>(null), [error,setError] = useState(false), [standing,setStanding] = useState<ScopedSpaceModeration|null>(null);
  const [binding,setBinding] = useState("");
  const generation = useRef(0), flight = useRef<number|null>(null);
  const refresh = useCallback(async (cursor: string|null = null) => {
    const token = generation.current;
    if (!account || flight.current === token) return;
    flight.current = token;
    try {
      const standing = await scopedSpaceModeration(spaceId);
      if (token !== generation.current) return;
      if (!standing.canKick && !standing.canBan && !standing.canPurge) {
        setStanding(standing);setRows([]);setNext(null);setError(false);setBinding(`${account}:${spaceId}`);return;
      }
      const page = await privateReports(account,spaceId,cursor);
      if (token !== generation.current) return;
      setStanding(standing); setRows((old) => cursor ? [...old,...page.rows.filter((r) => !old.some((p) => p.reportId === r.reportId))] : page.rows); setNext(page.nextCursor); setError(false);setBinding(`${account}:${spaceId}`);
    } catch { if (token === generation.current) {setRows([]);setStanding(null);setError(true);setBinding(`${account}:${spaceId}`);} }
    finally {if (flight.current === token) flight.current = null;}
  },[account,spaceId]);
  useEffect(() => {generation.current++;setRows([]);void refresh(); const timer = setInterval(() => void refresh(),10_000);return () => {generation.current++;clearInterval(timer);};},[refresh]);
  const confirm = useConfirm(), moderate = useScopedModeration(spaceId);
  const terminal = (row: ReportRow, state: 1|2) => void confirm({title:state === 1 ? text.dismiss : text.resolve,description:text.id+": "+row.reportId,confirmLabel:state === 1 ? text.dismiss : text.resolve,tone:"neutral",action:async () => {try {await resolveReport(spaceId,row.reportId,state);void refresh();return {ok:true};}catch{return {ok:false,message:text.error};}}});
  const remove = (row: ReportRow) => void confirm({title:messages.scopedSpaces.deleteMessage,description:messages.scopedSpaces.deleteMessageDetail(spaceId),confirmLabel:messages.scopedSpaces.deleteMessage,tone:"danger",action:async () => {
    if (!row.channelId || !row.messageId) return {ok:false,message:text.error};
    try {await scopedDeleteMessage(spaceId,row.channelId,row.messageId);return {ok:true};}catch{return {ok:false,message:text.error};}
  }}).then((answer) => {if (answer.status === "confirmed") toast.show({tone:"positive",title:text.messageDeleted,action:{label:text.resolve,onAction:() => terminal(row,2)}});});
  const permitted = standing !== null && (standing.canKick || standing.canBan || standing.canPurge);
  if (!account || binding !== `${account}:${spaceId}`) return null;
  if (!permitted && !error) return null;
  return <section className="report-queue" aria-label={text.reports} data-reports-queue="">
    <div className="report-actions"><h5 data-type="panel-title">{text.reports}</h5><HubButton variant="ghost" onClick={() => void refresh()}>{text.refresh}</HubButton></div>
    {error ? <p role="status">{text.error}</p> : rows.length === 0 ? <p>{text.empty}</p> : rows.map((row) => <article className="report-row" key={row.reportId}>
      <div className="report-actions"><strong>{text.reasons[row.reason - 1]}</strong><small>{row.state === 2 ? text.resolved : row.state === 1 ? text.dismissed : text.open}</small></div>
      <small>{new Date(row.createdAtMs).toLocaleString(localeTag)} · {text.id}: {row.reportId.slice(0,8)}</small>
      <p>{row.targetAccount ?? spaceId}</p>{row.note && <p dir="auto">{row.note}</p>}
      {row.evidence.length > 0 && <div className="report-evidence">{row.evidence.map((e) => <blockquote key={e.messageId}><small>{text[e.check]} · {new Date(e.createdAtMs).toLocaleString(localeTag)}</small><p dir="auto">{e.text}</p>{e.truncated && <small>{text.truncated}</small>}</blockquote>)}</div>}
      {row.state === 0 && <div className="report-actions"><HubButton variant="secondary" size="sm" onClick={() => terminal(row,1)}>{text.dismiss}</HubButton><HubButton variant="primary" size="sm" onClick={() => terminal(row,2)}>{text.resolve}</HubButton>
        {row.messageId && standing?.canPurge && <HubButton variant="quiet" size="sm" onClick={() => remove(row)}>{messages.scopedSpaces.deleteMessage}</HubButton>}
        {row.targetAccount && standing?.canKick && <HubButton variant="quiet" size="sm" onClick={() => moderate({kind:"kick",accountId:row.targetAccount!},row.targetAccount!)}>{messages.scopedSpaces.removeMember}</HubButton>}
        {row.targetAccount && standing?.canBan && <HubButton variant="quiet" size="sm" onClick={() => moderate({kind:"ban",accountId:row.targetAccount!},row.targetAccount!)}>{messages.scopedSpaces.banMember}</HubButton>}
      </div>}
    </article>)}
    {next && <HubButton variant="secondary" onClick={() => void refresh(next)}>{text.more}</HubButton>}
  </section>;
}
