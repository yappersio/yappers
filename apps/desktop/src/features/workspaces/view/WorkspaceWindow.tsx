import { HubTooltip } from "../../../shared/ui/primitive/HubTooltip";
import { HubTextField } from "../../../shared/ui/primitive/HubTextField";
import { memo, useCallback, useLayoutEffect, useRef, useState, type CSSProperties, type KeyboardEvent, type MouseEvent, type PointerEvent } from "react";
import { File, Hash, Headphones, ListTree, MessageCircle, MoreHorizontal, PanelsTopLeft, PanelTop, Pin, Search, Users, Video, X } from "lucide-react";
import type { AppSnapshot, ContactSnapshot } from "../../../bridge/backend";
import { HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { RelayCutRing } from "../../../shared/ui/geometry/RelayCutRing";
import type { ConversationSource, SpaceRoom, WorkspaceWindow as WindowModel } from "../model/types";
import { WorkspaceSourceContent } from "../sources/WorkspaceSourceContent";
import { WorkspaceRecipient } from "../sources/WorkspaceProfileContext";
import { WorkspaceCallActions } from "./WorkspaceCallActions";
import type { MessageCatalog } from "../../../i18n/types";
const WindowBody = memo(WorkspaceSourceContent);

export const workspaceSourceIcon = (kind: WindowModel["source"]["kind"]) => kind === "dm" ? MessageCircle : kind === "group" ? Users : kind === "channel" ? Hash : kind === "voice" || kind === "stage" ? Headphones : kind === "share" ? Video : kind === "pins" ? Pin : kind === "space" ? ListTree : File;

interface Props {
  window: WindowModel;
  title: string;
  subtitle?: string;
  focused: boolean;
  floating: boolean;
  floatingLayer?: number;
  moving: boolean;
  /** Sides shared with a neighbouring pane: their line belongs to the gap's seam. */
  hiddenCutSides?: string;
  accountId: string;
  contacts: ContactSnapshot[];
  canonicalRevision: number;
  onSnapshot(snapshot: AppSnapshot): void;
  text: MessageCatalog["workspaces"];
  onFocus(id: string): void;
  onMove(id: string, event: PointerEvent<HTMLElement>): void;
  onPromote(id: string): void;
  onToggleFloating(id: string): void;
  onClose(id: string): void;
  onMenu(id: string, event: MouseEvent<HTMLElement> | KeyboardEvent<HTMLElement>): void;
  onMembers(id: string, trigger: HTMLElement): void;
  onOpenSource?(source: ConversationSource): boolean | void;
  /** A Space window's tree picked `room`. */
  onSelectRoom?(id: string, room: SpaceRoom): void;
}

export const WorkspaceWindow = memo(function WorkspaceWindow(props: Props) {
  const { window, text } = props;
  const searchTrigger = useRef<HTMLButtonElement | null>(null);
  const searchInput = useRef<HTMLInputElement | null>(null);
  const [searchOpen, setSearchOpen] = useState(false);
  const [typedQuery, setTypedQuery] = useState("");
  const [query, setQuery] = useState("");
  const [matches, setMatches] = useState<number | null>(null);
  const Icon = workspaceSourceIcon(window.source.kind);
  const chat = window.source.kind === "dm" || window.source.kind === "group" || window.source.kind === "channel";
  const searchLabel = window.source.kind === "dm" ? text.searchLoadedMessages : text.search;

  useLayoutEffect(() => { if (searchOpen) searchInput.current?.focus(); }, [searchOpen]);
  const closeWindow = useCallback(() => props.onClose(window.id), [props.onClose, window.id]);
  const selectRoom = useCallback((room: SpaceRoom) => props.onSelectRoom?.(window.id, room), [props.onSelectRoom, window.id]);
  const closeSearch = useCallback(() => { setSearchOpen(false); setTypedQuery(""); setQuery(""); setMatches(null); searchTrigger.current?.focus(); }, []);

  const frameClass = `workspace-window${props.focused ? " is-focused" : ""}${props.floating ? " is-floating" : ""}${props.moving ? " is-moving" : ""}`;
  const layerStyle = props.floating ? { "--workspace-floating-layer": props.floatingLayer } as CSSProperties : undefined;
  return <>
    <div className={`workspace-material${props.focused ? " is-focused" : ""}${props.floating ? " is-floating" : ""}${props.moving ? " is-moving" : ""}`} style={layerStyle} aria-hidden="true" />
    <section className={frameClass} style={layerStyle} data-workspace-window={window.id} role="region" aria-label={props.subtitle ? `${props.title} · ${props.subtitle}` : props.title}
      onPointerDown={() => props.onFocus(window.id)} onFocusCapture={() => props.onFocus(window.id)}
      onContextMenu={event => {
        if (event.defaultPrevented || (event.target instanceof Element && event.target.closest("input,textarea,[contenteditable=true]"))) return;
        event.preventDefault(); event.stopPropagation(); props.onMenu(window.id, event);
      }}>
      <RelayCutRing hiddenSides={props.hiddenCutSides} />
      <header className="workspace-window-header" data-workspace-grip={window.id} tabIndex={props.focused ? 0 : -1} aria-label={props.title} aria-haspopup="menu"
        onPointerDown={event => props.onMove(window.id, event)}
        onDoubleClick={event => { if (event.target instanceof Element && !event.target.closest("button,input")) props.onPromote(window.id); }}
        onContextMenu={event => { event.preventDefault(); event.stopPropagation(); props.onMenu(window.id, event); }}
        onKeyDown={event => { if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) { event.preventDefault(); event.stopPropagation(); props.onMenu(window.id, event); } }}>
        <Icon aria-hidden="true" className="workspace-window-kind" />
        <div className="workspace-window-identity"><HubTooltip kind="truncation" label={props.title}><span className="workspace-window-title" data-type="panel-title" data-user-text="">{props.title}</span></HubTooltip>{props.subtitle && <HubTooltip kind="truncation" label={props.subtitle}><span className="workspace-window-subtitle" data-type="caption" data-user-text="">{props.subtitle}</span></HubTooltip>}</div>
        {/* More first, then the window's own tools, then Close last, always shown. The call
            actions keep a fixed three-slot lane so joining, ringing or leaving never moves
            More/Float/Close (#110); a text channel has no call actions at all. */}
        <div className="workspace-window-actions">
          {(window.source.kind === "dm" || window.source.kind === "group") && (
            <span className="workspace-window-calls">
              <WorkspaceCallActions source={window.source as ConversationSource} accountId={props.accountId} />
            </span>
          )}
          <HubIconButton label={text.menu} size="sm" onClick={event => props.onMenu(window.id, event)} icon={<MoreHorizontal size={14} />} />
          <HubIconButton
            label={props.floating ? text.tile : text.float}
            size="sm"
            pressed={props.floating}
            data-workspace-tool="floating"
            icon={<PanelTop aria-hidden="true" size={14} />}
            iconAlt={<PanelsTopLeft aria-hidden="true" size={14} />}
            onClick={() => props.onToggleFloating(window.id)}
          />
          {window.source.kind === "dm" ? <WorkspaceRecipient source={window.source} onMembers={() => {}} /> : window.source.kind !== "files" && window.source.kind !== "pins" && <HubIconButton label={text.members} size="sm" onClick={event => props.onMembers(window.id, event.currentTarget)} icon={<Users size={14} />} />}
          {chat && <HubIconButton ref={searchTrigger} data-workspace-tool="search" label={searchLabel} size="sm" pressed={searchOpen} onClick={() => { if (searchOpen) closeSearch(); else setSearchOpen(true); }} icon={<Search size={14} />} />}
          <HubIconButton label={text.close} size="sm" className="workspace-window-close"
            onClick={closeWindow} icon={<X size={14} />} />
        </div>
        {searchOpen && <form className="workspace-window-search" onSubmit={event => { event.preventDefault(); event.stopPropagation(); setQuery(typedQuery.trim()); }}>
          <HubTextField leading={<Search size={13} aria-hidden="true" />} ref={searchInput} value={typedQuery} aria-label={`${searchLabel}: ${props.title}`} placeholder={searchLabel} onChange={event => setTypedQuery(event.target.value)} onKeyDown={event => { if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); closeSearch(); } }} />
          {matches !== null && query && <output aria-live="polite" data-type="meta">{matches}</output>}<button type="button" aria-label={text.cancel} onClick={closeSearch}><X size={13} /></button>
        </form>}
      </header>
      <div className="workspace-window-body" data-workspace-body="true">
        <WindowBody source={window.source} accountId={props.accountId} contacts={props.contacts}
          canonicalRevision={props.canonicalRevision} onSnapshot={props.onSnapshot}
          focused={props.focused} searchQuery={query} onSearchCount={setMatches}
          onSearchClose={closeSearch} onOpenSource={props.onOpenSource} onSelectRoom={selectRoom} onClose={closeWindow} />
      </div>
    </section>
  </>;
});
