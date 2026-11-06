import { useEffect, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { RefreshCw, Trash2 } from "lucide-react";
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
import { dropDownloadRow, mergeDownloadRows } from "./downloadsListModel";

/** Rows from the end at which the next page is read. */
const READ_AHEAD = 3;

/**
 * The files stored on this device, as a windowed list: only the rows in view are mounted, each
 * holds plain data (no previews), and the next page is read as the end comes near.
 */
export function DownloadsPanel({ session, reloadKey, onRemoved }: {
  session: CurrentSession;
  /** Changes when files were removed elsewhere (the cache was cleared): the list is read again. */
  reloadKey: number;
  /** Files left this device from the list. */
  onRemoved(): void;
}) {
  const { messages, localeTag } = useI18n(), text = messages.settings;
  const confirm = useConfirm();
  const [rows, setRows] = useState<DownloadRow[]>([]), [more, setMore] = useState(false), [removing, setRemoving] = useState(false);
  const [loaded, setLoaded] = useState(false), [reading, setReading] = useState(false), [failed, setFailed] = useState(false);
  /** Pages read so far: an empty page changes nothing else, yet the next one must still be asked for. */
  const [pages, setPages] = useState(0);
  const scan = useRef<DownloadScan | null>(null), alive = useRef(false), flight = useRef(false);
  /** Bumped by every refresh and on unmount: a page read for an older one is dropped on arrival. */
  const generation = useRef(0), scroller = useRef<HTMLDivElement>(null);
  const current = () => alive.current && session.current();
  const fail = (error: unknown) => {
    if (current()) toast.show({ tone: "danger", title: text.downloadsError(commandErrorCode(error)) });
  };
  async function read(reset: boolean) {
    if (!current() || (!reset && (flight.current || scan.current === null))) return;
    const mine = reset ? ++generation.current : generation.current;
    const live = () => current() && mine === generation.current;
    flight.current = true; setReading(true); setFailed(false);
    try {
      const source = reset ? await createDownloadScan(session, text.downloadsDm) : scan.current;
      if (!live() || source === null) return;
      scan.current = source;
      const page = await source.next();
      if (!live()) return;
      setRows((held) => reset ? page.rows : mergeDownloadRows(held, page.rows)); setMore(page.more); setLoaded(true); setPages((count) => count + 1);
      if (page.partial) toast.show({ tone: "warning", title: text.downloadsPartial });
    } catch (error) { if (live()) { setFailed(true); fail(error); } }
    finally { if (live()) { flight.current = false; setReading(false); } }
  }
  useEffect(() => {
    alive.current = true; void read(true);
    return () => { alive.current = false; generation.current++; flight.current = false; scan.current = null; };
  }, [session, reloadKey]);
  async function remove(row: DownloadRow) {
    if (removing || !current() || scan.current === null) return;
    const binding = scan.current.binding;
    setRemoving(true);
    let attempted = false;
    try {
      const answer = await confirm({ title: text.downloadsRemoveTitle, description: text.downloadsConfirm,
        confirmLabel: text.downloadsRemove, tone: "danger",
        target: { key: `${session.epoch}:${row.key}`, isCurrent: current, invalidatedMessage: text.downloadsChanged } });
      if (answer.status !== "confirmed" || !current()) return;
      attempted = true;
      await removeDownload(binding, row);
      if (current()) { setRows((held) => dropDownloadRow(held, row.key)); toast.show({ tone: "positive", title: text.downloadsRemoved }); onRemoved(); }
    } catch (error) { fail(error); }
    finally {
      // G5-01: a DM download this session remembers as saved would mask the file's new state.
      if (attempted && "dm" in row.target) {
        const [peerAccountId, deliveryId, contentId] = row.target.dm;
        dmTransfers.forget({ accountId: binding.accountId, peerAccountId, deliveryId, contentId }, row);
      }
      if (current()) setRemoving(false);
    }
  }
  /** Removes every removable file of the scan, one after the other, then reads the list again. */
  async function removeAll() {
    const source = scan.current;
    if (removing || !current() || source === null) return;
    setRemoving(true);
    let removed = 0, kept = 0;
    const take = async (list: readonly DownloadRow[]) => {
      for (const row of list) {
        if (!current()) return;
        if (!row.removable || row.sentByYou) continue;
        try {
          await removeDownload(source.binding, row);
          removed++;
        } catch { kept++; }
        if ("dm" in row.target) {
          const [peerAccountId, deliveryId, contentId] = row.target.dm;
          dmTransfers.forget({ accountId: source.binding.accountId, peerAccountId, deliveryId, contentId }, row);
        }
      }
    };
    try {
      const answer = await confirm({ title: text.downloadsRemoveAllTitle, description: text.downloadsRemoveAllConfirm,
        confirmLabel: text.downloadsRemoveAll, tone: "danger",
        target: { key: `${session.epoch}:all`, isCurrent: current, invalidatedMessage: text.downloadsChanged } });
      if (answer.status !== "confirmed" || !current()) return;
      await take(rows);
      for (let next = more; next && current();) {
        const page = await source.next();
        await take(page.rows);
        next = page.more;
      }
      if (!current()) return;
      toast.show({ tone: kept > 0 ? "warning" : "positive", title: text.downloadsRemovedAll(removed, kept) });
      onRemoved();
    } catch (error) { fail(error); }
    finally {
      if (current()) { setRemoving(false); void read(true); }
    }
  }
  const showLoader = reading || (more && !failed), count = rows.length + (showLoader ? 1 : 0);
  const virtualizer = useVirtualizer<HTMLDivElement, HTMLLIElement>({
    count, getScrollElement: () => scroller.current, overscan: 5, estimateSize: () => 64,
    getItemKey: (index) => rows[index]?.key ?? "loader", initialRect: { width: 320, height: 360 },
  });
  const items = virtualizer.getVirtualItems(), last = items.length === 0 ? -1 : items[items.length - 1].index;
  useEffect(() => {
    if (loaded && more && !failed && !reading && last >= rows.length - READ_AHEAD) void read(false);
  }, [loaded, more, failed, reading, pages, last, rows.length]);
  return <HubSurface as="section" material="raised" className="settings-group settings-downloads"
    aria-label={text.downloadsTitle}
    header={<div className="downloads-heading">
      <h3 data-type="panel-title">{text.downloadsTitle}</h3>
      <div className="downloads-heading-actions">
        <HubButton size="sm" variant="secondary" icon={<Trash2 />}
          disabled={removing || !rows.some((row) => row.removable && !row.sentByYou)}
          onClick={() => void removeAll()}>{text.downloadsRemoveAll}</HubButton>
        <HubIconButton label={text.downloadsRefresh} icon={<RefreshCw />} size="sm"
          disabled={removing} onClick={() => void read(true)} />
      </div>
    </div>}>
    {loaded && !reading && !more && rows.length === 0 && <p className="downloads-empty" data-type="caption">{text.downloadsEmpty}</p>}
    {count > 0 && <div ref={scroller} className="downloads-scroller">
      <ul className="downloads-files" style={{ height: virtualizer.getTotalSize() }}>
        {items.map((item) => {
          const row = rows[item.index];
          return <li key={item.key} ref={virtualizer.measureElement} data-index={item.index}
            className={row === undefined ? "downloads-file downloads-loading" : "downloads-file"}
            style={{ transform: `translateY(${item.start}px)` }}>
            {row === undefined
              ? <span role="status" data-type="caption"><HubSpinner size={16} /> {messages.common.loading}</span>
              : <>
                <div className="downloads-text">
                  <bdi className="downloads-name" data-type="row-title">{visibleAttachmentName(row.fileName)}</bdi>
                  <p className="downloads-meta" data-type="caption">
                    {"space" in row.target && <><bdi>{row.sender}</bdi> · </>}
                    <bdi>{row.location}</bdi> · {formatBytes(row.plaintextBytes, localeTag, messages.common.units)}
                    {row.sentByYou && <> · {text.downloadsSentByYou}</>}
                  </p>
                </div>
                {!row.sentByYou && <HubButton size="sm" variant="secondary" icon={<Trash2 />}
                  disabled={removing || !row.removable} onClick={() => void remove(row)}>{text.downloadsRemove}</HubButton>}
              </>}
          </li>;
        })}
      </ul>
    </div>}
  </HubSurface>;
}
