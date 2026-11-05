import { useEffect, useRef, useState } from "react";
import { ArrowRight, RefreshCw, Trash2 } from "lucide-react";
import { commandErrorCode } from "../../bridge/backend";
import { createDownloadScan, removeDownload, type DownloadRow, type DownloadScan } from "../../bridge/downloadsBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { formatBytes } from "../../i18n/format";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { dmTransfers } from "../messages/dmAttachmentStore";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubSurface } from "../../shared/ui/primitive/HubSurface";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import type { CurrentSession } from "../../state/session/currentSession";
import { visibleAttachmentName } from "../../shared/files/attachmentSafety";

export function DownloadsPanel({ session }: { session: CurrentSession }) {
  const { messages, localeTag } = useI18n(), text = messages.settings;
  const confirm = useConfirm();
  const [rows, setRows] = useState<DownloadRow[]>([]), [more, setMore] = useState(false), [busy, setBusy] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [reading, setReading] = useState(false);
  const scan = useRef<DownloadScan | null>(null), alive = useRef(false), flight = useRef(false);
  const current = () => alive.current && session.current();
  const fail = (error: unknown) => {
    if (current()) toast.show({ tone: "danger", title: text.downloadsError(commandErrorCode(error)) });
  };
  async function read(reset: boolean) {
    if (flight.current || !current()) return;
    flight.current = true; setBusy(true); setReading(true);
    try {
      if (reset || scan.current === null) scan.current = await createDownloadScan(session, text.downloadsDm);
      const page = await scan.current.next();
      if (!current()) return;
      setRows(page.rows); setMore(page.more); setLoaded(true);
      if (page.partial) toast.show({ tone: "warning", title: text.downloadsPartial });
    } catch (error) { fail(error); }
    finally { flight.current = false; if (current()) { setBusy(false); setReading(false); } }
  }
  useEffect(() => {
    alive.current = true; void read(true);
    return () => { alive.current = false; };
  }, [session]);
  async function remove(row: DownloadRow) {
    if (flight.current || !current() || scan.current === null) return;
    const binding = scan.current.binding;
    flight.current = true; setBusy(true);
    let attempted = false;
    try {
      const answer = await confirm({ title: text.downloadsRemoveTitle, description: text.downloadsConfirm,
        confirmLabel: text.downloadsRemove, tone: "danger",
        target: { key: `${session.epoch}:${row.key}`, isCurrent: current, invalidatedMessage: text.downloadsChanged } });
      if (answer.status !== "confirmed" || !current()) return;
      attempted = true;
      await removeDownload(binding, row);
      if (current()) toast.show({ tone: "positive", title: text.downloadsRemoved });
    } catch (error) { fail(error); }
    finally {
      // G5-01: a DM download this session remembers as saved would mask the file's new state.
      if (attempted && "dm" in row.target) {
        const [peerAccountId, deliveryId, contentId] = row.target.dm;
        dmTransfers.forget({ accountId: binding.accountId, peerAccountId, deliveryId, contentId }, row);
      }
      flight.current = false;
      if (current()) { setBusy(false); if (attempted) void read(true); }
    }
  }
  return <HubSurface as="section" material="raised" className="settings-group settings-downloads"
    aria-label={text.downloadsTitle}
    header={<div className="downloads-heading">
      <h3 data-type="panel-title">{text.downloadsTitle}</h3>
      <HubIconButton label={text.downloadsRefresh} icon={<RefreshCw />} size="sm"
        disabled={busy} onClick={() => void read(true)} />
    </div>}>
    {reading && <p className="downloads-loading" role="status"><HubSpinner size={16} /> {messages.common.loading}</p>}
    {loaded && !reading && rows.length === 0 && <p>{more ? text.downloadsContinueHint : text.downloadsEmpty}</p>}
    <ul className="downloads-files">
      {rows.map((row) => <li key={row.key} className="downloads-file">
        <bdi className="downloads-name" data-type="row-title">{visibleAttachmentName(row.fileName)}</bdi>
        <div className="downloads-origin" data-type="caption">
          {"space" in row.target && <bdi>{row.sender}</bdi>}
          <bdi>{row.location}</bdi>
        </div>
        <div className="downloads-file-footer">
          <span data-type="caption">{formatBytes(row.plaintextBytes, localeTag, messages.common.units)}
            {row.sentByYou && <> · <span>{text.downloadsSentByYou}</span></>}
          </span>
          {!row.sentByYou && <HubButton size="sm" variant="secondary" icon={<Trash2 />}
            disabled={busy || !row.removable} onClick={() => void remove(row)}>{text.downloadsRemove}</HubButton>}
        </div>
      </li>)}
    </ul>
    {more && <div className="downloads-more">
      <HubButton size="sm" variant="secondary" icon={<ArrowRight />} disabled={busy}
        onClick={() => void read(false)}>{text.downloadsNext}</HubButton>
    </div>}
  </HubSurface>;
}
