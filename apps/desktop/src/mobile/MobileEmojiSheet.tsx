import { CloseIcon } from "../shared/ui/icons/HubIcons";
import { Smile } from "lucide-react";
import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useI18n } from "../i18n/I18nProvider";
import { EmojiPickerBody, type EmojiPickerProps } from "../features/composer/EmojiPicker";
import { HubIconButton } from "../shared/ui/primitive/HubButton";
import { useLayer } from "../shared/ui/overlay/layerStack";
import { useLayerRoot } from "../shared/ui/overlay/useLayerRoot";
import "./MobileEmojiSheet.css";
import { mobileHaptic } from "./mobileHaptic";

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
    {open && <EmojiSheet id={id} opener={trigger.current} onClose={() => change(false)} onPick={onPick} />}</>;
}

function EmojiSheet({ id, opener, onClose, onPick }: { id: string; opener: HTMLElement | null; onClose(): void; onPick(emoji: string): void }) {
  const { messages } = useI18n();
  const root = useLayerRoot("modal");
  const surface = useRef<HTMLDivElement>(null);
  const picked = useRef(false);
  const input = useRef(opener?.closest('form[data-scope="composer"]')?.querySelector<HTMLTextAreaElement>("textarea") ?? null);
  useLayer(true, { kind: "sheet", modal: true, element: () => surface.current, onDismiss: onClose,
    opener, returnFocus: () => !picked.current });
  useLayoutEffect(() => { (document.activeElement instanceof HTMLElement ? document.activeElement : null)?.blur(); surface.current?.focus({ preventScroll: true }); }, []);
  const content = <div className="mobile-emoji-overlay" data-mobile-layer="sheet">
    <button type="button" tabIndex={-1} className="mobile-emoji-scrim" aria-label={messages.common.close} onClick={onClose} />
    <div ref={surface} id={id} role="dialog" aria-modal="true" aria-label={messages.composer.emojiPickerLabel}
      tabIndex={-1} className="mobile-emoji-sheet">
      <header><h2>{messages.composer.emojiPickerLabel}</h2><HubIconButton label={messages.common.close} icon={<CloseIcon aria-hidden="true" />} onClick={onClose} /></header>
      <EmojiPickerBody onPick={(emoji) => {
        mobileHaptic("toggle"); picked.current = true; onClose(); onPick(emoji);
        requestAnimationFrame(() => { if (input.current?.isConnected) input.current.focus({ preventScroll: true }); });
      }} />
    </div>
  </div>;
  return root ? createPortal(content, root) : content;
}
