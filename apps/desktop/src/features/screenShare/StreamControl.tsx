// Remote control of a watched screen (`controlModel.ts`, `controlStore.ts`): the Request control
// button of a monitor share, the layer that captures this device's pointer and keyboard while it
// controls, and the "X is controlling" banner every viewer and the controller see. Escape twice or
// the visible Stop gives control back. A phone maps touch to a pointer (tap, long press, two-finger
// scroll) and offers an on-screen keyboard toggle.

import { Hand, Keyboard, MousePointer2, MousePointerClick } from "lucide-react";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type ChangeEventHandler,
  type CompositionEventHandler,
  type KeyboardEventHandler,
  type ReactNode,
  type RefObject,
} from "react";

import { toast } from "../../shared/ui/overlay/toast";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { useI18n } from "../../i18n/I18nProvider";
import type { StreamPeer } from "../../bridge/screenShareBridge";

import {
  ControlBatcher,
  EscapeTwice,
  TouchGesture,
  controlButton,
  controlKeyOf,
  controlKeyUpOf,
  controlModifiers,
  controlPoint,
  isTextKey,
  refusalNotice,
} from "./controlModel";
import { controls, useViewerControl } from "./controlStore";
import { mediaRegistry } from "./watchController";

const FLUSH_MS = 16;

function frameBox(canvas: HTMLElement, mediaKey: string): { left: number; top: number; width: number; height: number } {
  const rect = canvas.getBoundingClientRect();
  const size = mediaRegistry.getState(mediaKey).size;
  if (size === null) return { left: rect.left, top: rect.top, width: rect.width, height: rect.height };
  const scale = Math.min(rect.width / size.width, rect.height / size.height);
  const width = size.width * scale;
  const height = size.height * scale;
  return {
    left: rect.left + (rect.width - width) / 2,
    top: rect.top + (rect.height - height) / 2,
    width,
    height,
  };
}

export function focusControlLayer(layer: HTMLElement, input: HTMLTextAreaElement | null, touch: boolean): void {
  if (!touch) input?.focus();
  else if (layer.ownerDocument.activeElement !== input) layer.focus();
}

/**
 * The control button and the capturing layer of the watched screen `mediaKey`; both `null` while
 * the tile is not the focused watched screen. `banner` names who controls now, for every viewer.
 */
export function useStreamControl(
  mediaKey: string | null,
  active: boolean,
  nameOf: (peer: StreamPeer) => string,
): { button: ReactNode; layer: ReactNode; banner: ReactNode; controlling: boolean } {
  const text = useI18n().messages.screenShare;
  const key = active ? mediaKey : null;
  const control = useViewerControl(key);
  const [now, setNow] = useState(() => Date.now());
  const layerRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLTextAreaElement | null>(null);
  const batch = useRef(new ControlBatcher());
  const timer = useRef<number | null>(null);
  const escapes = useRef(new EscapeTwice());
  const touch = useRef(new TouchGesture());
  const pointers = useRef(new Map<number, number>());
  const controlling = control.own === "controlling" && key !== null;

  // A no, an expiry or a revoke is told once.
  useEffect(() => {
    if (key === null) return;
    const refusal = refusalNotice(control);
    if (refusal === null) return;
    const title = refusal === "declined" ? text.controlDeclined
      : refusal === "expired" ? text.controlExpired : text.controlRevoked;
    toast.show({ tone: "info", title, owner: "screen-share", dedupeKey: `control-${refusal}` });
    controls.refusalSeen(key);
  }, [key, control, text]);

  // After a no, Request comes back once the rest is over.
  useEffect(() => {
    if (control.restUntil <= Date.now()) return undefined;
    const handle = window.setTimeout(() => setNow(Date.now()), control.restUntil - Date.now());
    return () => window.clearTimeout(handle);
  }, [control.restUntil]);

  const send = useCallback(() => {
    if (key === null) return;
    const events = batch.current.take();
    if (events.length > 0) mediaRegistry.sendControlInput(key, events);
  }, [key]);

  const stop = useCallback(() => {
    if (key === null) return;
    batch.current.clear();
    controls.answered(key, { status: "released" });
    mediaRegistry.releaseControl(key).catch(() => undefined);
  }, [key]);

  // The layer's loop runs only while this device controls and the tile shows it.
  useEffect(() => {
    if (!controlling) {
      if (timer.current !== null) window.clearInterval(timer.current);
      timer.current = null;
      batch.current.clear();
      return undefined;
    }
    timer.current = window.setInterval(send, FLUSH_MS);
    return () => {
      if (timer.current !== null) window.clearInterval(timer.current);
      timer.current = null;
      touch.current = new TouchGesture();
      pointers.current.clear();
      send();
    };
  }, [controlling, send]);

  // A layer that goes away leaves nothing held.
  useEffect(() => () => {
    batch.current.clear();
  }, [key]);

  if (key === null) return { button: null, layer: null, banner: null, controlling: false };

  const state = controlButton(control, now);
  const phone = isMobileRuntime();
  const button = state.kind === "hidden" ? null : state.kind === "ask" ? (
    <HubIconButton size="sm" data-call-part="control" disabled={state.disabled}
      label={text.controlRequest} icon={<MousePointer2 size={16} />}
      onClick={() => {
        controls.asked(key);
        mediaRegistry.requestControl(key).catch(() => controls.answerUnavailable(key));
      }} />
  ) : state.kind === "asked" ? (
    <HubIconButton size="sm" data-call-part="control" label={text.controlAsked} disabled
      icon={<MousePointerClick size={16} />} onClick={() => undefined} />
  ) : (
    <>
      <HubIconButton size="sm" data-call-part="control-stop" label={text.controlStop}
        pressed icon={<Hand size={16} />} onClick={stop} />
      {phone && (
        <HubIconButton size="sm" data-call-part="control-keyboard" label={text.controlKeyboard}
          icon={<Keyboard size={16} />} onClick={() => inputRef.current?.focus()} />
      )}
    </>
  );

  const layer = controlling ? (
    <div ref={layerRef} className="call-tile-control" data-part="control-layer" tabIndex={0}
      aria-label={text.controlLayer}
      onPointerDown={(event) => {
        event.preventDefault();
        focusControlLayer(event.currentTarget, inputRef.current, phone || event.pointerType === "touch");
        event.currentTarget.setPointerCapture(event.pointerId);
        const box = frameBox(event.currentTarget, key);
        const point = controlPoint(event.clientX, event.clientY, box);
        if (event.pointerType === "touch") {
          touch.current.pointerDown(event.pointerId, event.clientX, event.clientY, performance.now(), point.y);
          return;
        }
        batch.current.moveTo(point.x, point.y, controlModifiers(event));
        const code = event.button === 2 ? 2 : event.button === 1 ? 3 : 1;
        pointers.current.set(event.pointerId, code);
        batch.current.button(true, code, point.x, point.y);
      }}
      onPointerMove={(event) => {
        const box = frameBox(event.currentTarget, key);
        const point = controlPoint(event.clientX, event.clientY, box);
        if (event.pointerType === "touch") {
          const ticks = touch.current.move(event.pointerId, point.y);
          if (ticks !== 0) batch.current.wheel(ticks);
          return;
        }
        batch.current.moveTo(point.x, point.y, controlModifiers(event));
      }}
      onPointerUp={(event) => {
        const box = frameBox(event.currentTarget, key);
        const point = controlPoint(event.clientX, event.clientY, box);
        if (event.pointerType === "touch") {
          const gesture = touch.current.pointerUp(event.pointerId, event.clientX, event.clientY, performance.now());
          if (gesture !== null) {
            batch.current.moveTo(point.x, point.y, 0);
            const code = gesture.kind === "rightClick" ? 2 : 1;
            batch.current.button(true, code, point.x, point.y);
            batch.current.button(false, code, point.x, point.y);
          }
          return;
        }
        const code = pointers.current.get(event.pointerId);
        if (code === undefined) return;
        pointers.current.delete(event.pointerId);
        batch.current.button(false, code, point.x, point.y);
      }}
      onLostPointerCapture={(event) => {
        // Normal implicit capture loss follows pointerup, which already removed this id.
        if (!touch.current.has(event.pointerId) && !pointers.current.has(event.pointerId)) return;
        touch.current = new TouchGesture();
        pointers.current.clear();
        batch.current.releaseHeld();
      }}
      onPointerCancel={(event) => {
        touch.current.cancel(event.pointerId);
        const code = pointers.current.get(event.pointerId);
        pointers.current.delete(event.pointerId);
        if (code !== undefined) batch.current.cancelButton(code);
      }}
      onWheel={(event) => {
        event.preventDefault();
        batch.current.scroll(event.deltaY, event.deltaMode);
      }}
      onContextMenu={(event) => event.preventDefault()}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          if (escapes.current.press(performance.now())) stop();
          return;
        }
        const code = controlKeyOf(event.key, controlModifiers(event));
        if (code !== null) {
          event.preventDefault();
          batch.current.key(true, code, controlModifiers(event));
        }
      }}
      onKeyUp={(event) => {
        const code = controlKeyUpOf(event.key, controlModifiers(event), (held) => batch.current.holds(held));
        if (code !== null) {
          event.preventDefault();
          batch.current.key(false, code, controlModifiers(event));
        }
      }}
      onBlur={(event) => {
        if (event.currentTarget.contains(event.relatedTarget)) return;
        // Losing focus stops the capture, not the grant: the person comes back with a click.
        // Everything held still gets its up before the layer lets go.
        batch.current.releaseHeld();
        send();
        batch.current.clear();
      }}
    >
      <ControlTextArea inputRef={inputRef} phone={phone}
        onChange={(event) => {
          const native = event.nativeEvent as InputEvent;
          if (native.isComposing) return;
          const value = event.currentTarget.value;
          if (value !== "") batch.current.text(value);
          event.currentTarget.value = "";
        }}
        onCompositionEnd={(event) => {
          if (event.data !== "") batch.current.text(event.data);
          if (inputRef.current !== null) inputRef.current.value = "";
        }}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            if (escapes.current.press(performance.now())) stop();
            event.preventDefault();
            return;
          }
          const code = controlKeyOf(event.key, controlModifiers(event));
          if (code !== null) {
            event.preventDefault();
            batch.current.key(true, code, controlModifiers(event));
            return;
          }
          if (isTextKey(event) === false && event.key !== "Unidentified") return;
        }}
        onKeyUp={(event) => {
          const code = controlKeyUpOf(event.key, controlModifiers(event), (held) => batch.current.holds(held));
          if (code !== null) {
            event.preventDefault();
            batch.current.key(false, code, controlModifiers(event));
          }
        }}
      />
    </div>
  ) : null;

  const banner = controlling ? (
    <ControlBannerView name="" message={text.controlYou} />
  ) : control.controller === null ? null : (
    <ControlBannerView name={nameOf(control.controller)} />
  );

  return { button, layer, banner, controlling };
}

/**
 * The layer's text field. It never takes focus on its own: only an explicit pointer-down on the
 * layer (or the phone's keyboard toggle) focuses it, so a grant cannot capture typing aimed
 * elsewhere. Its keys stop here: the layer around it handles keys too, and one press must count
 * once (a single Escape must never read as the two that release control).
 */
export function ControlTextArea({
  inputRef,
  phone,
  onChange,
  onCompositionEnd,
  onKeyDown,
  onKeyUp,
}: {
  inputRef: RefObject<HTMLTextAreaElement | null>;
  phone: boolean;
  onChange: ChangeEventHandler<HTMLTextAreaElement>;
  onCompositionEnd: CompositionEventHandler<HTMLTextAreaElement>;
  onKeyDown: KeyboardEventHandler<HTMLTextAreaElement>;
  onKeyUp: KeyboardEventHandler<HTMLTextAreaElement>;
}) {
  return (
    <textarea ref={inputRef} className="call-tile-control-input" value="" aria-hidden={!phone}
      onChange={onChange} onCompositionEnd={onCompositionEnd}
      onKeyDown={(event) => {
        event.stopPropagation();
        onKeyDown(event);
      }}
      onKeyUp={(event) => {
        event.stopPropagation();
        onKeyUp(event);
      }} />
  );
}

/** "X is controlling", shown to every viewer and to the controller. */
export function ControlBannerView({ name, message }: { name: string; message?: string }) {
  const text = useI18n().messages.screenShare;
  return (
    <span className="call-tile-control-banner" data-part="control-banner" role="status">
      {message ?? text.controlActive(name)}
    </span>
  );
}
