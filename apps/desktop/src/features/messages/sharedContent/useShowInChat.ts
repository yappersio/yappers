// "Show in chat" from a row of the shared-content panel (test round 1, T23): one jump at a time,
// its outcome kept for the row that asked. A jump that finds the message on screen leaves nothing
// behind; one that could not says why under its row, with a way to go on when there is one (the
// message is further back than one attempt reads).

import { useCallback, useRef, useState } from "react";

import type { MessageCatalog } from "../../../i18n/types";

import type { SharedJumpNote } from "./SharedItems";

/** How a jump ended: on screen, further back than it read, gone, failed, or overtaken by a newer one. */
export type ShowResult = "shown" | "further" | "missing" | "failed" | "stale";

type Phase = "busy" | "further" | "missing" | "failed";

interface Held {
  key: string;
  phase: Phase;
}

/** The note under a row for a jump that did not land (pure). */
export function showInChatNote(
  phase: Phase,
  text: Pick<MessageCatalog["sharedContent"], "jumpMissing" | "jumpFailed" | "jumpFurther" | "keepLoading">,
  keepLoading: () => void,
): SharedJumpNote | null {
  switch (phase) {
    case "busy":
      return null;
    case "missing":
      return { text: text.jumpMissing, action: null };
    case "failed":
      return { text: text.jumpFailed, action: null };
    case "further":
      return { text: text.jumpFurther, action: { label: text.keepLoading, onAction: keepLoading } };
  }
}

export interface ShowInChat {
  /** The jump asked by the row `key` is running. */
  busy(key: string): boolean;
  /** The note for the row `key`, if its last jump did not land. */
  note(key: string, text: Parameters<typeof showInChatNote>[1]): SharedJumpNote | null;
  /** Starts a jump for the row `key`; it replaces the running one, whose outcome is then dropped. */
  run(key: string, jump: () => Promise<ShowResult>): void;
}

export function useShowInChat(): ShowInChat {
  const [held, setHeld] = useState<Held | null>(null);
  const generation = useRef(0);
  const last = useRef<{ key: string; jump: () => Promise<ShowResult> } | null>(null);

  const run = useCallback((key: string, jump: () => Promise<ShowResult>) => {
    generation.current += 1;
    const mine = generation.current;
    last.current = { key, jump };
    setHeld({ key, phase: "busy" });
    // A jump that throws leaves the row busy for good: it counts as failed.
    void jump()
      .catch((): ShowResult => "failed")
      .then((result) => {
        if (mine !== generation.current) return;
        setHeld(result === "shown" || result === "stale" ? null : { key, phase: result });
      });
  }, []);

  return {
    busy: (key) => held?.key === key && held.phase === "busy",
    note: (key, text) => {
      if (held === null || held.key !== key) return null;
      return showInChatNote(held.phase, text, () => {
        const again = last.current;
        if (again !== null) run(again.key, again.jump);
      });
    },
    run,
  };
}
