import { useEffect, useReducer, useRef } from "react";

import { commandErrorCode } from "../../bridge/commandErrors";

/** What a sticker row shows: its picture, its loading tile, or the file card. */
export type StickerBytesView =
  | { kind: "loading" }
  | { kind: "shown"; url: string }
  | { kind: "fallback" };

/** A sticker row's read: what it shows, which read runs, and whether the file's arrival retries. */
export interface StickerBytesState {
  view: StickerBytesView;
  attempt: number;
  retryWhenHeld: boolean;
}

/** What happens to a sticker row's read. */
export type StickerBytesEvent =
  | { kind: "loaded"; url: string }
  /** `refused`: the host's refusal, which no fetch changes; `held`: whether the file was here. */
  | { kind: "failed"; refused: boolean; held: boolean }
  | { kind: "held" };

export const STICKER_BYTES_START: StickerBytesState = { view: { kind: "loading" }, attempt: 0, retryWhenHeld: false };

/**
 * The read's steps. A loaded sticker shows. A refusal shows the file card for
 * good. Any other failure while the file was not here (the sender or the
 * network unreachable) shows the file card until the file arrives some other
 * way, when the read runs once more from its loading tile.
 */
export function stickerBytesStep(state: StickerBytesState, event: StickerBytesEvent): StickerBytesState {
  switch (event.kind) {
    case "loaded":
      return { ...state, view: { kind: "shown", url: event.url }, retryWhenHeld: false };
    case "failed":
      return { ...state, view: { kind: "fallback" }, retryWhenHeld: !event.refused && !event.held };
    case "held":
      return state.retryWhenHeld
        ? { view: { kind: "loading" }, attempt: state.attempt + 1, retryWhenHeld: false }
        : state;
  }
}

/**
 * A received sticker's checked bytes as an object URL (review M4). The host
 * fetches a sticker it does not hold before it answers, so the row shows the
 * loading tile while that runs; see {@link stickerBytesStep} for a failure.
 * `held` says whether this device holds the sticker's file, and `refused`
 * which error codes are the host's refusals. Nothing is read while `enabled`
 * is false.
 */
export function useStickerBytes(
  key: string,
  held: boolean,
  load: () => Promise<Uint8Array>,
  refused: (code: string) => boolean,
  enabled = true,
): StickerBytesView {
  const [state, dispatch] = useReducer(stickerBytesStep, STICKER_BYTES_START);
  const heldNow = useRef(held);
  heldNow.current = held;

  useEffect(() => {
    if (held) dispatch({ kind: "held" });
  }, [held]);

  useEffect(() => {
    if (!enabled) return undefined;
    let live = true;
    let created: string | null = null;
    load()
      .then((bytes) => {
        if (!live) return;
        const copy = new ArrayBuffer(bytes.byteLength);
        new Uint8Array(copy).set(bytes);
        created = URL.createObjectURL(new Blob([copy], { type: "image/webp" }));
        dispatch({ kind: "loaded", url: created });
      })
      .catch((error: unknown) => {
        if (live) dispatch({ kind: "failed", refused: refused(commandErrorCode(error)), held: heldNow.current });
      });
    return () => {
      live = false;
      if (created !== null) URL.revokeObjectURL(created);
    };
    // `load` and `refused` are read for the row `key` names; a new closure alone is no new sticker.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, state.attempt, enabled]);

  return state.view;
}
