// Remote control's page-side rules (`controlStore.ts`, `StreamControl.tsx`): the viewer's request
// state, the controller's pointer and keyboard mapping, and the batcher that keeps a controller
// inside the host's limits. Nothing here talks to the host; the bridge does.

import {
  CONTROL_BATCH_MAX_EVENTS,
  CONTROL_EVENT_KIND,
  CONTROL_KEY,
  CONTROL_MODIFIER,
  CONTROL_TEXT_MAX_CHARS,
  type ControlAvailability,
  type ControlInputEvent,
  type StreamPeer,
} from "../../bridge/screenShareBridge";

/** What a viewer may do now with the screen of one media key. */
export interface ViewerControl {
  /** Who controls the screen now, `null` for no one. */
  controller: StreamPeer | null;
  /** This device's own request: idle, asked, or controlling. */
  own: "idle" | "asked" | "controlling";
  /** The sharer's answer, for the button. */
  answer: "none" | "declined" | "revoked" | "expired" | "unavailable";
  /** Whether the grant lets this device send OS-level shortcuts. */
  allowShortcuts: boolean;
  /** Before this moment the Request button rests after a no. */
  restUntil: number;
  /** Whether the sharer announced that this monitor can be controlled. */
  availability: ControlAvailability | "unknown";
}

export const NO_CONTROL: ViewerControl = {
  controller: null,
  own: "idle",
  answer: "none",
  allowShortcuts: false,
  restUntil: 0,
  availability: "unknown",
};

/** A status the bridge sends for one watcher. */
export type ViewerControlStatus =
  | { status: "available" }
  | { status: "unavailable" }
  | { status: "granted"; allowShortcuts: boolean }
  | { status: "declined" }
  | { status: "revoked" }
  | { status: "expired" }
  | { status: "activity"; controller: StreamPeer | null };

/** The viewer's state after one permission. */
export function controlAnswered(
  current: ViewerControl,
  update: ViewerControlStatus,
  now: number,
  restMs: number,
): ViewerControl {
  switch (update.status) {
    case "available":
      return current.own === "idle"
        ? { ...current, controller: null, answer: "none", availability: "ready" }
        : current;
    case "unavailable":
      return {
        ...current,
        own: "idle",
        answer: "unavailable",
        controller: null,
        availability: "unsupported",
      };
    case "granted":
      // Only an answer to this device's own request may start control: a
      // sharer must never capture the keystrokes of a viewer who never asked.
      if (current.own !== "asked" && current.own !== "controlling") return current;
      return {
        ...current,
        own: "controlling",
        answer: "none",
        allowShortcuts: update.allowShortcuts,
      };
    case "declined":
      return { ...current, own: "idle", answer: "declined", restUntil: now + restMs };
    case "revoked":
      return {
        ...current,
        own: "idle",
        answer: current.own === "controlling" ? "revoked" : current.answer,
        restUntil: now + restMs,
      };
    case "expired":
      return { ...current, own: "idle", answer: "expired", restUntil: now + restMs };
    case "activity":
      return { ...current, controller: update.controller };
    default:
      return current;
  }
}

/** What the Request/Stop button says now. */
export type ControlButton =
  | { kind: "ask"; disabled: boolean }
  | { kind: "asked" }
  | { kind: "controlling" }
  | { kind: "hidden" };

export function controlButton(control: ViewerControl, now: number): ControlButton {
  if (control.own === "controlling") return { kind: "controlling" };
  if (control.own === "asked") return { kind: "asked" };
  if (control.availability !== "ready") return { kind: "hidden" };
  return { kind: "ask", disabled: now < control.restUntil };
}

/** What a no says once. */
export function refusalNotice(control: ViewerControl): "declined" | "revoked" | "expired" | null {
  return control.answer === "declined" || control.answer === "revoked" || control.answer === "expired"
    ? control.answer
    : null;
}

const SCALE = 65_535;

/** A point inside the watched picture, normalised to 0..=65535. */
export function controlPoint(clientX: number, clientY: number, box: { left: number; top: number; width: number; height: number }): { x: number; y: number } {
  const clamp = (value: number) => Math.max(0, Math.min(SCALE, Math.round(value)));
  return {
    x: clamp(((clientX - box.left) / Math.max(1, box.width)) * SCALE),
    y: clamp(((clientY - box.top) / Math.max(1, box.height)) * SCALE),
  };
}

/** The modifier bits a keyboard or pointer event holds. */
export function controlModifiers(event: { ctrlKey: boolean; altKey: boolean; shiftKey: boolean; metaKey: boolean }): number {
  return (event.ctrlKey ? CONTROL_MODIFIER.control : 0)
    | (event.altKey ? CONTROL_MODIFIER.alt : 0)
    | (event.shiftKey ? CONTROL_MODIFIER.shift : 0)
    | (event.metaKey ? CONTROL_MODIFIER.meta : 0);
}

/**
 * A key sent as a code rather than text; `null` for a key that is text or unknown. A letter is
 * text unless Ctrl, Alt or Meta is held: Ctrl+C, Ctrl+V and the like travel as a chord.
 */
export function controlKeyOf(key: string, modifiers = 0): number | null {
  const letter = /^[a-z]$/i.exec(key)?.[0].toLowerCase();
  if (letter !== undefined) {
    if ((modifiers & (CONTROL_MODIFIER.control | CONTROL_MODIFIER.alt | CONTROL_MODIFIER.meta)) === 0) {
      return null;
    }
    return CONTROL_KEY[letter as keyof typeof CONTROL_KEY];
  }
  switch (key) {
    case "Enter": return CONTROL_KEY.enter;
    case "Backspace": return CONTROL_KEY.backspace;
    case "Tab": return CONTROL_KEY.tab;
    case "Escape": return CONTROL_KEY.escape;
    case "ArrowLeft": return CONTROL_KEY.arrowLeft;
    case "ArrowRight": return CONTROL_KEY.arrowRight;
    case "ArrowUp": return CONTROL_KEY.arrowUp;
    case "ArrowDown": return CONTROL_KEY.arrowDown;
    case "Delete": return CONTROL_KEY.delete;
    case "Home": return CONTROL_KEY.home;
    case "End": return CONTROL_KEY.end;
    case "PageUp": return CONTROL_KEY.pageUp;
    case "PageDown": return CONTROL_KEY.pageDown;
    case " ": return CONTROL_KEY.space;
    case "Control": return CONTROL_KEY.control;
    case "Alt": return CONTROL_KEY.alt;
    case "Shift": return CONTROL_KEY.shift;
    case "Meta": return CONTROL_KEY.meta;
    default: {
      const f = /^F([1-9]|1[0-2])$/.exec(key);
      return f === null ? null : CONTROL_KEY.f1 + Number(f[1]) - 1;
    }
  }
}

/**
 * The key a key-up releases. A letter sent as a chord (Ctrl+C) is still held after its modifier
 * went up first, so its up travels as the same code even with no modifier left; a letter that was
 * never sent down stays text.
 */
export function controlKeyUpOf(key: string, modifiers: number, held: (code: number) => boolean): number | null {
  const code = controlKeyOf(key, modifiers);
  if (code !== null) return code;
  const letter = /^[a-z]$/i.exec(key)?.[0].toLowerCase();
  if (letter === undefined) return null;
  const chord = CONTROL_KEY[letter as keyof typeof CONTROL_KEY];
  return held(chord) ? chord : null;
}

/**
 * The text an input event commits, or `null` while an IME composition is still open. A controller
 * never sends half a composed character: the host's text input would see the candidate, not the
 * person's word.
 */
export function committedText(value: string, composing: boolean): string | null {
  if (composing || value === "") return null;
  return value;
}

/** Whether a keyboard event is printable text (which goes as Unicode text, IME-safe). */
export function isTextKey(event: { key: string; ctrlKey: boolean; altKey: boolean; metaKey: boolean }): boolean {
  if (event.ctrlKey || event.altKey || event.metaKey) return false;
  return [...event.key].length === 1 && event.key !== "\u007f";
}

function event(kind: number, values: Partial<ControlInputEvent> = {}): ControlInputEvent {
  return { kind, modifiers: 0, x: 0, y: 0, code: 0, text: "", ...values };
}

/**
 * The controller's one batch queue: pointer moves are coalesced to the newest, buttons and keys
 * wait in order, and text is split to the host's per-batch character bound. `take` never returns
 * more than one batch.
 */
export class ControlBatcher {
  private pending: ControlInputEvent[] = [];
  private move: ControlInputEvent | null = null;
  private characters = 0;
  private heldKeys = new Set<number>();
  private heldButtons = new Set<number>();
  private last = { x: 0, y: 0 };

  get empty(): boolean {
    return this.pending.length === 0 && this.move === null;
  }

  /** Whether this layer sent `code` down and not up yet. */
  holds(code: number): boolean {
    return this.heldKeys.has(code);
  }

  /** The last pointer point sent, for a wheel's window check and a cancelled button. */
  get lastPoint(): { x: number; y: number } {
    return this.last;
  }

  moveTo(x: number, y: number, modifiers: number): void {
    this.move = event(CONTROL_EVENT_KIND.move, { x, y, modifiers });
    this.last = { x, y };
  }

  button(down: boolean, code: number, x: number, y: number): void {
    if (down) this.heldButtons.add(code);
    else this.heldButtons.delete(code);
    this.last = { x, y };
    this.pending.push(event(down ? CONTROL_EVENT_KIND.buttonDown : CONTROL_EVENT_KIND.buttonUp, { code, x, y }));
  }

  /** A cancelled pointer releases its button where the pointer last was, never at (0, 0). */
  cancelButton(code: number): void {
    this.button(false, code, this.last.x, this.last.y);
  }

  wheel(delta: number): void {
    // The tick count travels in x; the sharer checks the window at its own last pointer point.
    this.pending.push(event(CONTROL_EVENT_KIND.wheel, { x: delta }));
  }

  key(down: boolean, code: number, modifiers: number): void {
    if (down) this.heldKeys.add(code);
    else this.heldKeys.delete(code);
    this.pending.push(event(down ? CONTROL_EVENT_KIND.keyDown : CONTROL_EVENT_KIND.keyUp, { code, modifiers }));
  }

  /**
   * Queues the ups for everything this layer still holds. A blur or a lost pointer must never
   * leave a key or button down on the sharer's machine.
   */
  releaseHeld(): void {
    const ups: ControlInputEvent[] = [];
    for (const code of this.heldKeys) {
      ups.push(event(CONTROL_EVENT_KIND.keyUp, { code }));
    }
    for (const code of this.heldButtons) {
      ups.push(event(CONTROL_EVENT_KIND.buttonUp, { code, x: this.last.x, y: this.last.y }));
    }
    // A press that has not gone out yet never does: behind its release it would stay down.
    this.pending = this.pending.filter((next) =>
      !(next.kind === CONTROL_EVENT_KIND.keyDown && this.heldKeys.has(next.code))
      && !(next.kind === CONTROL_EVENT_KIND.buttonDown && this.heldButtons.has(next.code)));
    // First, so a full batch can never leave one of them behind.
    this.pending.unshift(...ups);
    this.heldKeys.clear();
    this.heldButtons.clear();
  }

  text(value: string): void {
    for (const character of [...value]) {
      if (this.characters >= CONTROL_TEXT_MAX_CHARS) break;
      this.pending.push(event(CONTROL_EVENT_KIND.text, { text: character }));
      this.characters += 1;
    }
  }

  /**
   * The next batch; the pending move goes first, so a click lands where the pointer is. A press or
   * a release ends it: the sharer takes nothing after one in the same batch, as the click may have
   * changed the window the rest would meet.
   */
  take(): ControlInputEvent[] {
    const batch: ControlInputEvent[] = [];
    if (this.move !== null) {
      batch.push(this.move);
      this.move = null;
    }
    while (batch.length < CONTROL_BATCH_MAX_EVENTS && this.pending.length > 0) {
      const next = this.pending.shift();
      if (next === undefined) break;
      if (next.kind === CONTROL_EVENT_KIND.text) {
        this.characters = Math.max(0, this.characters - [...next.text].length);
      }
      batch.push(next);
      if (next.kind === CONTROL_EVENT_KIND.buttonDown || next.kind === CONTROL_EVENT_KIND.buttonUp) break;
    }
    return batch;
  }

  clear(): void {
    this.pending = [];
    this.move = null;
    this.characters = 0;
    this.heldKeys.clear();
    this.heldButtons.clear();
  }
}

/**
 * Escape twice within a second releases control, so a person whose pointer is captured always has
 * a keyboard way out.
 */
export class EscapeTwice {
  private last: number | null = null;

  /** Whether this Escape is the second of two within `windowMs`. */
  press(now: number, windowMs = 1_000): boolean {
    if (this.last !== null && now - this.last <= windowMs) {
      this.last = null;
      return true;
    }
    this.last = now;
    return false;
  }
}

/** A touch's gesture: a tap is a click, a long press a right click, two fingers scroll. */
export class TouchGesture {
  private start: { x: number; y: number; at: number; id: number } | null = null;
  private second: number | null = null;

  pointerDown(id: number, x: number, y: number, now: number): void {
    if (this.start === null) this.start = { x, y, at: now, id };
    else if (this.second === null && id !== this.start.id) this.second = id;
  }

  /** What a lifted pointer means; `null` while a finger remains or a gesture scrolled. */
  pointerUp(id: number, x: number, y: number, now: number): { kind: "click" } | { kind: "rightClick" } | null {
    if (this.second !== null) {
      this.second = null;
      return null;
    }
    const start = this.start;
    if (start === null || start.id !== id) return null;
    this.start = null;
    if (Math.hypot(x - start.x, y - start.y) > 12) return null;
    return now - start.at >= 500 ? { kind: "rightClick" } : { kind: "click" };
  }

  get twoFingers(): boolean {
    return this.second !== null;
  }
}
