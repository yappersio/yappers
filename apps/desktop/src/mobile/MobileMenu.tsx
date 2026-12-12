import { CloseIcon } from "../shared/ui/icons/HubIcons";
import { cloneElement, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode, type PointerEvent, type KeyboardEvent } from "react";
import { createPortal } from "react-dom";
import { ArrowLeft, Check, ChevronRight } from "lucide-react";
import { useMobileCopy } from "./mobileCopy";
import { HubButton, HubIconButton } from "../shared/ui/primitive/HubButton";
import { HubSlider } from "../shared/ui/primitive/HubSlider";
import { menuExclusivity, ariaKeyShortcuts, menuKey, menuNavItems, type HubMenuEntry } from "../shared/ui/primitive/menuModel";
import { EMPTY_TYPEAHEAD } from "../shared/ui/overlay/selectModel";
import type { HubMenuTrigger, HubMenuTriggerProps, HubContextMenuTargetProps } from "../shared/ui/primitive/HubMenu";
import { useLayer } from "../shared/ui/overlay/layerStack";
import { useLayerRoot } from "../shared/ui/overlay/useLayerRoot";
import { playMorph } from "../shared/ui/overlay/useHubFloating";
import "./MobileMenu.css";
import { mobileReducedMotion, settleMobileSpring } from "./mobileSpring";
import { activeMobileMotion } from "../shared/theme/mobileKit";

/** The existing menu model presented as touch controls, without replacing feature actions. */
export function MobileMenuSheet({ label, items, onClose, opener, focusFallback, id: suppliedId }: {
  label: string; items: readonly HubMenuEntry[]; onClose(): void;
  opener?: HTMLElement | null; focusFallback?(): HTMLElement | null; id?: string;
}) {
  const copy = useMobileCopy();
  const generatedId = useId();
  const id = suppliedId ?? generatedId;
  const root = useLayerRoot("modal");
  const surface = useRef<HTMLDivElement>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const focusAfterBack = useRef<string | null>(null);
  const typeahead = useRef(EMPTY_TYPEAHEAD);
  const [path, setPath] = useState<{ id: string; label: string }[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const generation = useRef(0);
  const dragging = useRef<{ id: number; y: number; time: number; lastY: number; velocity: number; distance: number; height: number } | null>(null);
  const suppressHandleClick = useRef(0);
  const settle = useRef<{ stop(): void } | null>(null);
  const sheetOffset = useRef(0);
  useEffect(() => () => settle.current?.stop(), []);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  // Read submenu entries from the current model, so checked values and async feature state stay live.
  let entries = items;
  let title = label;
  for (const level of path) {
    const find = (list: readonly HubMenuEntry[]): HubMenuEntry | undefined => {
      for (const entry of list) {
        if (entry.id === level.id && entry.kind === "submenu") return entry;
        if (entry.kind === "group") { const nested = find(entry.items); if (nested) return nested; }
      }
      return undefined;
    };
    const current = find(entries);
    if (current?.kind !== "submenu") break;
    entries = current.items;
    title = current.label;
  }
  function close() { generation.current += 1; closeRef.current(); }
  function back() {
    if (path.length > 0) {
      focusAfterBack.current = path.at(-1)?.id ?? null;
      setPath((current) => current.slice(0, -1));
    } else close();
  }
  useLayer(true, {
    kind: "sheet", modal: true, element: () => surface.current,
    onDismiss: close, onEscape: () => { back(); return true; },
    opener, returnFocus: true, focusFallback,
  });
  useLayoutEffect(() => menuExclusivity.claim(close), []);
  // A look's own sheet entry replaces the shell's CSS one.
  useLayoutEffect(() => {
    const motion = activeMobileMotion();
    const element = surface.current;
    if (element && opener && !mobileReducedMotion()) {
      element.dataset.kitMotion = "";
      const entry = playMorph(element, opener.getBoundingClientRect());
      return () => entry?.cancel();
    }
    if (motion.sheet === undefined || element === null || mobileReducedMotion()) return undefined;
    element.dataset.kitMotion = "";
    const entry = element.animate(motion.sheet, { duration: motion.durations.sheet, easing: motion.easing });
    return () => entry.cancel();
  }, []);
  function rows() { return Array.from(viewport.current?.querySelectorAll<HTMLElement>('[data-mobile-menu-row], [role="slider"]') ?? []); }
  useLayoutEffect(() => {
    typeahead.current = EMPTY_TYPEAHEAD;
    const visibleRows = rows();
    const target = visibleRows.find((row) => row.dataset.mobileMenuRow === focusAfterBack.current) ?? visibleRows[0] ?? surface.current;
    focusAfterBack.current = null;
    target?.focus({ preventScroll: true });
  }, [path.length]);
  function onMenuKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.defaultPrevented) return;
    const visibleRows = rows();
    const current = visibleRows.findIndex((row) => row === document.activeElement);
    const trigger = document.activeElement instanceof HTMLElement && document.activeElement.dataset.mobileSubmenu === "true";
    const result = menuKey(menuNavItems(entries), event, current, {
      submenu: path.length > 0, onSubmenuTrigger: trigger, typeahead: typeahead.current,
      now: performance.now(), collator: new Intl.Collator(document.documentElement.lang || undefined, { sensitivity: "base" }),
    });
    typeahead.current = result.typeahead;
    if (result.action.type === "focus") { event.preventDefault(); visibleRows[result.action.index]?.focus(); }
    else if (result.action.type === "open-submenu") { event.preventDefault(); (document.activeElement as HTMLElement)?.click(); }
    else if (result.action.type === "close-submenu") { event.preventDefault(); back(); }
    // Tab stays inside the modal's normal focus trap, including its back and close controls.
  }
  useEffect(() => () => { generation.current += 1; }, []);
  function activate(key: string, action: () => void | Promise<void>) {
    if (busy !== null) return;
    const currentGeneration = generation.current;
    const result = action();
    if (result === undefined) { close(); return; }
    setBusy(key);
    const settle = () => { if (generation.current === currentGeneration) close(); };
    void result.then(settle, settle);
  }
  function dragStart(event: PointerEvent<HTMLButtonElement>) {
    if (!event.isPrimary || event.button !== 0) return;
    settle.current?.stop();
    surface.current?.removeAttribute("data-settling");
    event.currentTarget.setPointerCapture(event.pointerId);
    dragging.current = { id: event.pointerId, y: event.clientY - sheetOffset.current, lastY: event.clientY, time: event.timeStamp, velocity: 0,
      distance: 0, height: surface.current?.getBoundingClientRect().height ?? window.innerHeight };
    surface.current?.setAttribute("data-dragging", "");
  }
  function dragMove(event: PointerEvent<HTMLButtonElement>) {
    const drag = dragging.current;
    if (drag === null || event.pointerId !== drag.id) return;
    const now = event.timeStamp;
    drag.velocity = (event.clientY - drag.lastY) / Math.max(1, now - drag.time);
    drag.lastY = event.clientY;
    drag.time = now;
    drag.distance = event.clientY - drag.y;
    const offset = drag.distance < 0 ? -Math.sqrt(-drag.distance) * 2
      : drag.distance > drag.height ? drag.height + Math.sqrt(drag.distance - drag.height) * 2 : drag.distance;
    sheetOffset.current = offset;
    surface.current?.style.setProperty("--sheet-drag", `${offset}px`);
  }
  function dragEnd(cancelled: boolean, event: PointerEvent<HTMLButtonElement>) {
    const drag = dragging.current;
    if (drag !== null && drag.id !== event.pointerId) return;
    dragging.current = null;
    suppressHandleClick.current = performance.now() + 300;
    surface.current?.removeAttribute("data-dragging");
    if (drag === null || surface.current === null) return;
    const elapsed = event.timeStamp - drag.time;
    if (!cancelled) {
      const finalDelta = event.clientY - drag.lastY;
      if (Math.abs(finalDelta) > .5 && elapsed > 0 && elapsed <= 100) drag.velocity = finalDelta / elapsed;
      drag.distance = event.clientY - drag.y;
      const offset = drag.distance < 0 ? -Math.sqrt(-drag.distance) * 2
        : drag.distance > drag.height ? drag.height + Math.sqrt(drag.distance - drag.height) * 2 : drag.distance;
      sheetOffset.current = offset;
      surface.current.style.setProperty("--sheet-drag", `${offset}px`);
    }
    const velocity = elapsed >= 0 && elapsed <= 100 ? drag.velocity : 0;
    const dismiss = !cancelled && (drag.distance > 96 || (drag.distance > 32 && velocity > .65));
    const target = surface.current;
    target.setAttribute("data-settling", "true");
    settle.current = settleMobileSpring(sheetOffset.current, dismiss ? drag.height + 24 : 0,
      velocity, offset => {
        sheetOffset.current = offset;
        target.style.setProperty("--sheet-drag", `${offset}px`);
      }, () => { target.removeAttribute("data-settling"); if (dismiss) close(); });
  }
  function row(key: string, disabled: boolean, action: () => void, body: ReactNode, checked?: boolean, role?: "menuitemcheckbox" | "menuitemradio", tone?: string, shortcut?: string, submenu = false) {
    return <button key={key} type="button" className="mobile-menu-row" role={role ?? "menuitem"}
      data-mobile-menu-row={key} data-mobile-submenu={submenu || undefined} aria-haspopup={submenu ? "menu" : undefined}
      aria-disabled={disabled || busy !== null || undefined} aria-checked={checked} aria-busy={busy === key || undefined}
      aria-keyshortcuts={shortcut} data-tone={tone} onClick={() => { if (!disabled && busy === null) action(); }}>
      {body}{checked && <Check size={20} aria-hidden="true" />}{busy === key && <span role="status">{copy.busy}</span>}
    </button>;
  }
  function body(item: { label: string; icon?: ReactNode; description?: string }) {
    return <><span className="mobile-menu-icon" aria-hidden="true">{item.icon}</span><span className="mobile-menu-text">{item.label}{item.description && <small>{item.description}</small>}</span></>;
  }
  function render(entry: HubMenuEntry): ReactNode {
    switch (entry.kind) {
      case "separator": return <hr key={entry.id} className="mobile-menu-separator" />;
      case "group": return <div key={entry.id} role="group" aria-label={entry.label}>{entry.label && <p className="mobile-menu-group">{entry.label}</p>}{entry.items.map(render)}</div>;
      case "submenu": return row(entry.id, entry.disabled === true, () => setPath((current) => [...current, { id: entry.id, label: entry.label }]), <>{body(entry)}<ChevronRight size={20} aria-hidden="true" /></>, undefined, undefined, undefined, undefined, true);
      case "checkbox": return row(entry.id, entry.disabled === true, () => activate(entry.id, () => entry.onCheckedChange(!entry.checked)), body(entry), entry.checked, "menuitemcheckbox", undefined, entry.keyShortcuts ?? ariaKeyShortcuts(entry.shortcut));
      case "radio-group": return <div key={entry.id} role="group" aria-label={entry.label || title}>{entry.label && !entry.labelHidden && <p className="mobile-menu-group">{entry.label}</p>}{entry.items.map((item) => row(`${entry.id}:${item.value}`, item.disabled === true, () => activate(`${entry.id}:${item.value}`, () => { if (item.value !== entry.value) entry.onValueChange(item.value); }), body(item), item.value === entry.value, "menuitemradio"))}</div>;
      case "slider": return <div className="mobile-menu-slider" key={entry.id}><HubSlider label={entry.label} value={entry.value} min={entry.min} max={entry.max} step={entry.step} format={entry.format} disabled={entry.disabled || busy !== null} onValueChange={entry.onValueChange} onValueCommit={entry.onValueCommit} menuRow={{ id: `${id}-slider-${entry.id}`, onFocus() {}, onBlur() {} }} />{entry.description && <small>{entry.description}</small>}</div>;
      default: return row(entry.id, entry.disabled === true, () => activate(entry.id, entry.onSelect), body(entry), undefined, undefined, entry.tone, entry.keyShortcuts ?? ariaKeyShortcuts(entry.shortcut));
    }
  }
  const content = <div className="mobile-menu-overlay" data-mobile-layer="sheet"
    onPointerDown={(event) => event.stopPropagation()} onClick={(event) => event.stopPropagation()}>
    <button className="mobile-menu-scrim" type="button" aria-label={copy.close} tabIndex={-1} onClick={close} />
    <div ref={surface} id={id} role="dialog" aria-modal="true" aria-label={title} tabIndex={-1} className="mobile-menu-sheet" aria-busy={busy !== null || undefined}>
      <button type="button" className="mobile-menu-handle" aria-label={copy.close} onPointerDown={dragStart} onPointerMove={dragMove} onPointerUp={event => dragEnd(false, event)} onPointerCancel={event => dragEnd(true, event)} onClick={(event) => { if (event.detail === 0 && performance.now() >= suppressHandleClick.current) close(); }}><span /></button>
      <header>{path.length > 0 && <HubIconButton label={copy.back} onClick={back} icon={<ArrowLeft size={22} />} />}<h2>{title}</h2><HubIconButton label={copy.close} onClick={close} icon={<CloseIcon size={22} />} /></header>
      {entries.some((entry) => (entry.kind === undefined || entry.kind === "item") && entry.quickActions?.length) &&
        <div className="mobile-menu-reactions" role="group" aria-label={title}>
          {entries.flatMap((entry) => entry.kind === undefined || entry.kind === "item" ? entry.quickActions ?? [] : []).map((action) =>
            <button key={action.id} type="button" aria-label={action.label} aria-disabled={busy !== null || undefined}
              onClick={() => activate(action.id, action.onSelect)}>{action.icon}</button>)}
        </div>}
      <div ref={viewport} className="mobile-menu-viewport" role="menu" aria-label={title} onKeyDown={onMenuKeyDown}>{entries.map(render)}</div>
    </div>
  </div>;
  return root === null ? content : createPortal(content, root);
}

export function MobileMenu({ label, items, trigger: kind, defaultOpen = false }: {
  label: string; items: readonly HubMenuEntry[]; trigger?: HubMenuTrigger; defaultOpen?: boolean;
}) {
  const [open, setOpen] = useState(defaultOpen);
  const trigger = useRef<HTMLButtonElement>(null);
  const id = useId();
  const props: HubMenuTriggerProps = { ref: trigger, type: "button", "aria-haspopup": "menu", "aria-expanded": open, "aria-controls": open ? id : undefined, "data-state": open ? "open" : "closed", onClick: () => setOpen((value) => !value), onKeyDown: (event) => { if (event.key === "ArrowDown" || event.key === "ArrowUp") { event.preventDefault(); setOpen(true); } } };
  return <>{kind === undefined ? <HubButton variant="ghost" {...props}>{label}</HubButton> : kind.kind === "icon" ? <HubIconButton {...props} label={label} size={kind.size} icon={kind.icon} /> : cloneElement(kind.render(props), props)}{open && <MobileMenuSheet id={id} label={label} items={items} onClose={() => setOpen(false)} opener={trigger.current} />}</>;
}

/** A touch target also retains keyboard/context-menu access. Movement cancels a pending long press. */
export function MobileContextMenu({ label, items, children, renderTarget, focusFallback, disabled = false }: {
  label: string; items: readonly HubMenuEntry[]; children?: ReactNode; renderTarget?(props: HubContextMenuTargetProps): ReactNode; focusFallback?(): HTMLElement | null; disabled?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const anchor = useRef<HTMLElement | null>(null);
  const pending = useRef<{ timer: ReturnType<typeof setTimeout>; x: number; y: number } | null>(null);
  const swallow = useRef<{ listener: (event: MouseEvent) => void; timer: ReturnType<typeof setTimeout> } | null>(null);
  const id = useId();
  function cancel() { if (pending.current) clearTimeout(pending.current.timer); pending.current = null; }
  function stopSwallow() {
    if (swallow.current === null) return;
    window.removeEventListener("click", swallow.current.listener, true);
    clearTimeout(swallow.current.timer);
    swallow.current = null;
  }
  // A long press opens the sheet under the finger; the click that follows the release would
  // hit the scrim (or the row) and close or activate it at once. Swallow exactly that click.
  function swallowNextClick() {
    stopSwallow();
    const listener = (event: MouseEvent) => { event.preventDefault(); event.stopPropagation(); stopSwallow(); };
    swallow.current = { listener, timer: setTimeout(stopSwallow, 500) };
    window.addEventListener("click", listener, true);
  }
  useEffect(() => () => { cancel(); stopSwallow(); }, []);
  useEffect(() => {
    window.addEventListener("hub:mobile-swipe-start", cancel);
    return () => window.removeEventListener("hub:mobile-swipe-start", cancel);
  }, []);
  useEffect(() => { if (disabled) { cancel(); stopSwallow(); setOpen(false); } }, [disabled]);
  function show(target: HTMLElement, fromLongPress = false) {
    cancel();
    if (disabled) return;
    if (fromLongPress) swallowNextClick();
    anchor.current = focusFallback?.() ?? target;
    setOpen(true);
  }
  const props: HubContextMenuTargetProps = {
    "aria-label": label, "aria-haspopup": disabled ? undefined : "menu", "aria-expanded": open, "aria-controls": open ? id : undefined,
    onContextMenu: (event) => { if (!disabled) { event.preventDefault(); show(event.currentTarget); } },
    onKeyDown: (event) => { if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) { event.preventDefault(); show(event.currentTarget); } },
    onPointerDown: (event) => { cancel(); if (disabled || event.pointerType === "mouse" || !event.isPrimary) return; const target = event.currentTarget; pending.current = { x: event.clientX, y: event.clientY, timer: setTimeout(() => show(target, true), 420) }; },
    onPointerMove: (event) => { const value = pending.current; if (value && Math.hypot(value.x - event.clientX, value.y - event.clientY) > 10) cancel(); },
    onPointerUp: cancel, onPointerCancel: cancel,
  };
  return <>{renderTarget ? renderTarget(props) : <div {...props} tabIndex={0} className="hub-context-target">{children}</div>}{open && <MobileMenuSheet id={id} label={label} items={items} onClose={() => setOpen(false)} opener={anchor.current} focusFallback={focusFallback} />}</>;
}
