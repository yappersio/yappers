import { Smile } from "lucide-react";
import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useI18n } from "../i18n/I18nProvider";
import { EmojiPickerBody, type EmojiPickerProps } from "../features/composer/EmojiPicker";
import { HubIconButton } from "../shared/ui/primitive/HubButton";
import { useLayer } from "../shared/ui/overlay/layerStack";
import { playMorph } from "../shared/ui/overlay/useHubFloating";
import { useLayerRoot } from "../shared/ui/overlay/useLayerRoot";
import "./MobileEmojiSheet.css";
import { mobileHaptic } from "./mobileHaptic";
import { mobileReducedMotion } from "./mobileSpring";

export function MobileEmojiPicker({ onPick, disabled = false, onOpenChange, defaultOpen = false }: EmojiPickerProps) {
  const { messages } = useI18n();
  const [open, setOpen] = useState(defaultOpen);
  const trigger = useRef<HTMLButtonElement>(null);
  const id = useId();
  const change = (value: boolean) => { setOpen(value); onOpenChange?.(value); };
  useEffect(() => { if (disabled && open) change(false); }, [disabled, open]);
  return <><HubIconButton ref={trigger} label={messages.composer.emojiButton} icon={<Smile aria-hidden="true" />}
    disabled={disabled} aria-haspopup="dialog" aria-expanded={open} aria-controls={open ? id : undefined}
    onClick={() => change(!open)} />
    {open && <MobileEmojiSheet id={id} opener={trigger.current} onClose={() => change(false)} onPick={onPick} />}</>;
}

/** Where a sheet opened from: the element focus returns to, and the box it grows out of. */
export interface MobileSheetOrigin {
  opener: HTMLElement | null;
  from: DOMRect | null;
}

/**
 * The origin of a sheet a phone menu row opened: the row's box while the menu is still up (the
 * menu closes as its row is chosen), else the opener's; focus returns to the opener.
 */
export function mobileMenuRowOrigin(opener: HTMLElement | null, rowId: string): MobileSheetOrigin {
  const row = document.querySelector<HTMLElement>(`[data-mobile-menu-row="${CSS.escape(rowId)}"]`);
  return { opener, from: (row ?? opener)?.getBoundingClientRect() ?? null };
}

/**
 * The phone's emoji sheet: the composer's picker, and a message's full reaction picker (opened
 * from its menu's Add reaction, F29). With `from`, it grows out of that box.
 */
export function MobileEmojiSheet({ id, opener, from = null, label, onClose, onPick }: {
  id?: string; opener: HTMLElement | null; from?: DOMRect | null; label?: string;
  onClose(): void; onPick(emoji: string): void;
}) {
  const { messages } = useI18n();
  const root = useLayerRoot("modal");
  const surface = useRef<HTMLDivElement>(null);
  const picked = useRef(false);
  const drag = useRef<{ y: number; delta: number } | null>(null);
  const input = useRef(opener?.closest('form[data-scope="composer"]')?.querySelector<HTMLTextAreaElement>("textarea") ?? null);
  const title = label ?? messages.composer.emojiPickerLabel;
  // A pick hands focus to the composer it writes into; a reaction's, back to its message.
  useLayer(true, { kind: "sheet", modal: true, element: () => surface.current, onDismiss: onClose,
    opener, returnFocus: () => !picked.current || input.current === null });
  useLayoutEffect(() => {
    (document.activeElement instanceof HTMLElement ? document.activeElement : null)?.blur();
    const element = surface.current;
    element?.focus({ preventScroll: true });
    const origin = from ?? opener?.getBoundingClientRect();
    if (element === null || !origin || mobileReducedMotion()) return undefined;
    const morph = playMorph(element, origin);
    return () => morph?.cancel();
  }, []);
  const content = <div className="mobile-emoji-overlay" data-mobile-layer="sheet">
    <button type="button" tabIndex={-1} className="mobile-emoji-scrim" aria-label={messages.common.close} onClick={onClose} />
    <div ref={surface} id={id} role="dialog" aria-modal="true" aria-label={title}
      tabIndex={-1} className="mobile-emoji-sheet">
      <button type="button" className="mobile-emoji-grabber" aria-label={messages.common.close}
        onClick={(event) => { if (event.detail === 0) onClose(); }}
        onPointerDown={(event) => {
          if (event.button !== 0) return;
          event.currentTarget.setPointerCapture(event.pointerId);
          drag.current = { y: event.clientY, delta: 0 };
        }}
        onPointerMove={(event) => {
          if (!drag.current || !surface.current) return;
          drag.current.delta = Math.max(0, event.clientY - drag.current.y);
          surface.current.style.transform = `translateY(${drag.current.delta}px)`;
        }}
        onPointerUp={() => {
          const delta = drag.current?.delta ?? 0;
          drag.current = null;
          if (delta > 80) onClose();
          else if (surface.current) {
            surface.current.style.transform = "";
            if (!mobileReducedMotion()) surface.current.animate([
              { transform: `translateY(${delta}px)` }, { transform: "translateY(0)" },
            ], { duration: 140, easing: "ease-out" });
          }
        }}
        onPointerCancel={() => { drag.current = null; if (surface.current) surface.current.style.transform = ""; }}
      ><span aria-hidden="true" /></button>
      <EmojiPickerBody onClose={onClose} onPick={(emoji) => {
        mobileHaptic("toggle"); picked.current = true; onClose(); onPick(emoji);
        requestAnimationFrame(() => { if (input.current?.isConnected) input.current.focus({ preventScroll: true }); });
      }} />
    </div>
  </div>;
  return root ? createPortal(content, root) : content;
}
