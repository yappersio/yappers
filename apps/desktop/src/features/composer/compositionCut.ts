// An IME composing while its text is sent (finding #63, 2026-12-14). A phone keyboard keeps the word
// being typed in a composition; tapping Send sends the field with that word in it and clears it, and
// the keyboard then commits the composition into the cleared field, bringing part or all of the sent
// text back. The composition that was open at the clear belongs to the sent message: its changes
// are dropped until it ends, and so is the input event a browser fires right after `compositionend`
// in the same task. Decided by the composition's events, never by the text. A composition begun
// after the clear is typing and is never cut.

import { useEffect, useRef, type RefObject } from "react";

export interface CompositionCut {
  /** `compositionstart` on the field. */
  start(): void;
  /** `compositionend` on the field: the cut, if any, lasts until `settle`. */
  end(): void;
  /** The task after `compositionend`: changes count again. */
  settle(): void;
  /** The field is being cleared for a send: an open composition is the sent text's. */
  cut(): void;
  /** Whether a change of the field is the person's input (false while a cut composition commits). */
  accepts(): boolean;
}

export function createCompositionCut(): CompositionCut {
  let composing = false;
  let cutting: "no" | "open" | "ending" = "no";
  return {
    start() {
      composing = true;
      // A new composition can begin before the previous end timer runs.
      cutting = "no";
    },
    end() {
      composing = false;
      if (cutting === "open") cutting = "ending";
    },
    settle() {
      if (cutting === "ending") cutting = "no";
    },
    cut() {
      if (composing) cutting = "open";
    },
    accepts: () => cutting === "no",
  };
}

/** The cut for the composer's textarea, fed by its composition events (heard on the document, so a
 * textarea that mounts again later is still heard). */
export function useCompositionCut(input: RefObject<HTMLTextAreaElement | null>): CompositionCut {
  const cut = useRef<CompositionCut | null>(null);
  cut.current ??= createCompositionCut();
  useEffect(() => {
    const held = cut.current!;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const ours = (event: Event) => event.target !== null && event.target === input.current;
    const start = (event: Event) => {
      if (ours(event)) held.start();
    };
    const end = (event: Event) => {
      if (!ours(event)) return;
      held.end();
      if (timer !== null) clearTimeout(timer);
      timer = setTimeout(() => {
        timer = null;
        held.settle();
      }, 0);
    };
    document.addEventListener("compositionstart", start, true);
    document.addEventListener("compositionend", end, true);
    return () => {
      document.removeEventListener("compositionstart", start, true);
      document.removeEventListener("compositionend", end, true);
      if (timer !== null) clearTimeout(timer);
      held.end();
      held.settle();
    };
  }, [input]);
  return cut.current;
}
