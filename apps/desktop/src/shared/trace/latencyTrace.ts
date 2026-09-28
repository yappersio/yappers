// The UI side of the MC3 latency trace (scratchpad mc3-rootcause.md,
// "Instrumentation"): a ring of the last 5,000 events at
// `window.__hubTrace`, each with the Unix epoch time in microseconds, so it
// joins the desktop's `hub_latency` log lines by time and by `id8` (the
// first 8 hex digits of an operation or message id). Every call site guards
// with `TRACE_LATENCY`, a build-time constant: unset, Vite folds it to
// false and the calls and their arguments are compiled out, so the trace
// costs nothing.

/** Whether the latency trace is on (`VITE_HUB_TRACE_LATENCY=1`). */
export const TRACE_LATENCY = import.meta.env.VITE_HUB_TRACE_LATENCY === "1";

/** The ring's size. */
export const TRACE_RING = 5_000;

export interface TraceEntry {
  /** Unix epoch, microseconds. */
  t: number;
  event: string;
  fields: Record<string, unknown>;
}

interface TraceRing {
  entries: TraceEntry[];
  /** How many entries were written in all (the ring keeps the last `TRACE_RING`). */
  written: number;
}

declare global {
  interface Window {
    __hubTrace?: TraceRing;
  }
}

function ring(): TraceRing {
  window.__hubTrace ??= { entries: [], written: 0 };
  return window.__hubTrace;
}

/** Records one event; call only behind `if (TRACE_LATENCY)`. */
export function traceLatency(event: string, fields: Record<string, unknown> = {}): void {
  const entry: TraceEntry = {
    t: Math.round((performance.timeOrigin + performance.now()) * 1000),
    event,
    fields,
  };
  const target = ring();
  if (target.entries.length >= TRACE_RING) target.entries.shift();
  target.entries.push(entry);
  target.written += 1;
  console.debug("[hub_latency]", entry.t, event, fields);
}

/** The first 8 characters of an id, the key the desktop's log lines carry. */
export function id8(id: string | null | undefined): string | null {
  return id === null || id === undefined ? null : id.slice(0, 8);
}

/**
 * Counts keystrokes that land on a read-only text field (`input.dropped`),
 * once per page; only behind `if (TRACE_LATENCY)`.
 */
export function installDroppedInputTrace(): void {
  if (typeof document === "undefined") return;
  const marker = "__hubTraceInput";
  const flagged = document as Document & { [marker]?: boolean };
  if (flagged[marker] === true) return;
  flagged[marker] = true;
  document.addEventListener(
    "beforeinput",
    (event) => {
      const target = event.target;
      if (
        (target instanceof HTMLTextAreaElement || target instanceof HTMLInputElement) &&
        target.readOnly
      ) {
        traceLatency("input.dropped", { inputType: (event as InputEvent).inputType });
      }
    },
    { capture: true },
  );
}
