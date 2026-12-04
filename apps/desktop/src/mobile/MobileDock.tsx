import { Folder, Plus, LogIn, RefreshCw } from "lucide-react";
import { useEffect, useMemo, useRef, type PointerEvent } from "react";
import type { SwitcherProps } from "../app/shell/useSwitcherItem";
import { FolderArtGlyph } from "../features/dock/FolderArt";
import { SpaceMirrorBadge } from "../features/scopedSpaces/SpaceMirrorBadge";
import { useMirrorSpaces } from "../features/scopedSpaces/mirrorSpacesStore";
import { useDecor } from "../shared/theme/decorSlots";
import { switcherSpaceOrder } from "../app/shell/switcherModel";
import { useI18n } from "../i18n/I18nProvider";
import { MobileSpaceArt } from "./MobileSpaceArt";
import "./mobileDock.css";


/** The host retains folder expansion, layout mutations and menus; touch keeps native scrolling. */
function DockItem({ props, index, mirrored }: { props: SwitcherProps; index: number; mirrored: boolean }) {
  const item = props.items[index];
  const bindings = props.itemProps(index);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const start = useRef<{ x: number; y: number } | null>(null);
  const suppress = useRef(false);
  const element = useRef<HTMLButtonElement | null>(null);
  function cancel() { if (timer.current !== null) clearTimeout(timer.current); timer.current = null; }
  useEffect(() => cancel, []);
  function down(event: PointerEvent<HTMLButtonElement>) {
    if (event.pointerType === "mouse" || !event.isPrimary) return;
    cancel(); suppress.current = false; start.current = { x: event.clientX, y: event.clientY };
    timer.current = setTimeout(() => {
      timer.current = null;
      if (element.current && (item.kind === "space" || item.kind === "group")) {
        suppress.current = true; props.onContextMenu(item, element.current);
      }
    }, 500);
  }
  return <li data-kind={item.kind}>
    <button type="button" className="mobile-dock-space" ref={node => { element.current = node; bindings.ref(node); }}
      tabIndex={bindings.tabIndex} aria-label={bindings["aria-label"]} aria-current={bindings["aria-current"]}
      aria-expanded={bindings["aria-expanded"]} aria-describedby={bindings["aria-describedby"]} id={bindings.id}
      data-switcher-item={item.id} data-folder-frame={bindings["data-folder-frame"]} data-kind={item.kind}
      data-current={bindings["data-current"]} data-focus-target={bindings["data-focus-target"]} data-join-requests={bindings["data-join-requests"]} data-pending-join={bindings["data-pending-join"]}
      onFocus={bindings.onFocus} onKeyDown={bindings.onKeyDown} onContextMenu={bindings.onContextMenu}
      onPointerDown={down} onPointerMove={event => { if (start.current && Math.hypot(event.clientX - start.current.x, event.clientY - start.current.y) > 10) cancel(); }}
      onPointerUp={cancel} onPointerCancel={cancel} onPointerLeave={cancel}
      onClick={event => { cancel(); if (suppress.current) { suppress.current = false; return; } bindings.onClick(event); }}>
      {item.kind === "space" ? <MobileSpaceArt item={item} current={Boolean(bindings["aria-current"])} index={index} /> : item.kind === "group"
        ? <FolderArtGlyph accountId={props.accountId} folderId={item.folderId} size={32} spaces={item.children} />
        : item.kind === "create" ? <Plus size={24} aria-hidden="true" /> : <LogIn size={24} aria-hidden="true" />}
      <SpaceMirrorBadge mirrored={mirrored} />
      {(item.kind === "space" || item.kind === "group") && item.unread !== null && item.unread > 0 && <span className="mobile-dock-badge" aria-hidden="true">{item.unread > 99 ? "99+" : item.unread}</span>}
      {item.kind === "space" && (item.syncing !== null || item.refreshing || item.pendingJoin === true) && <span className="mobile-dock-state" aria-hidden="true">…</span>}
      {item.kind === "space" && item.voiceLive && <span className="mobile-dock-state" aria-hidden="true">◉</span>}
      {item.kind === "group" && <span className="mobile-dock-folder-count" aria-hidden="true"><Folder size={10} />{item.children.length}</span>}
    </button>
  </li>;
}

export function MobileDock(props: SwitcherProps) {
  const { messages } = useI18n();
  const Marks = useDecor("SpaceMarks");
  const mirror = useMirrorSpaces();
  const ids = useMemo(() => switcherSpaceOrder(props.items).map(item => item.spaceId),
    [props.items]);
  return <Marks accountId={props.accountId} ids={ids}>
    {props.status === "loading" && <div className="mobile-dock-loading" role="status" aria-label={messages.shell.switcher.refreshing}>{[0, 1, 2].map(key => <span key={key} />)}</div>}
    {props.status === "error" && <button type="button" className="mobile-dock-space" aria-label={messages.common.retry} onClick={props.onRetry}><RefreshCw size={22} /></button>}
    <ul className="mobile-dock-items" data-scroller="">{props.items.map((item, index) =>
      <DockItem key={item.id} props={props} index={index}
        mirrored={item.kind === "space" && mirror.spaces.has(item.spaceId)} />)}</ul>
  </Marks>;
}
