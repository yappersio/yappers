// What a Space invitation card does with its answers, apart from React (test round 1, T7). The
// card shows a cached answer and asks for its preview only when the reader presses Load preview,
// Join, Open or Try again; merely showing the row must not dial a sender-chosen endpoint. A press
// first looks afresh (`press`) and only then acts on what the look finds, never on what the card
// showed a while ago:
//  - Join, and the invitation stands: the join screen opens with the link filled in (the reader's
//    own Join there redeems it);
//  - Join or Open, and the reader is in the Space now (joined meanwhile, here or on another
//    device): the Space opens;
//  - anything else (expired, revoked, not for this account, invalid, nobody answered, the look
//    itself failed): the card shows the new state and nothing else happens.
// One look at a time: a press while a look is under way does nothing. Answers, and the action a
// press leads to, are dropped once the card has left the screen (`watch`'s stop).

import { createStore, type StoreApi } from "zustand/vanilla";

import type { ScopedJoinPreview } from "../../bridge/linkPreviewBridge";

import type { InvitePreviewCache } from "./invitePreviewCache";
import type { InviteCardAction } from "./inviteCardModel";

/** An answer about the link, or that the look itself failed (no account, no clock). */
export type InviteAnswer = ScopedJoinPreview | "failed";

export interface InviteCardStoreState {
  /** What the card knows of its link; null before the first answer. */
  answer: InviteAnswer | null;
  /** A look under way for a press: the button is busy. */
  busy: boolean;
}

/** What a press does once its fresh look has answered. */
export type InviteEffect =
  | { kind: "openSpace"; spaceId: string }
  | { kind: "prefillJoin" }
  | { kind: "stay" };

/** The effect of pressing `action` when a fresh look says `answer` (pure). */
export function inviteEffect(action: InviteCardAction, answer: InviteAnswer): InviteEffect {
  if (answer === "failed") return { kind: "stay" };
  // Load preview only asks the link for its details; the card then shows them and acts on none.
  if (action === "load") return { kind: "stay" };
  if (answer.status === "alreadyMember" && answer.spaceId !== null) {
    return action === "retry" ? { kind: "stay" } : { kind: "openSpace", spaceId: answer.spaceId };
  }
  if (answer.status === "open" && action === "join") return { kind: "prefillJoin" };
  return { kind: "stay" };
}

export interface InviteCardControllerDependencies {
  link: string;
  previews: Pick<InvitePreviewCache, "load" | "peek">;
  openSpace(spaceId: string): void;
  prefillJoin(): void;
  current?(): boolean;
}

export interface InviteCardController {
  store: StoreApi<InviteCardStoreState>;
  /** The card is on screen: presses may act. Returns the stop for when it leaves. */
  watch(): () => void;
  press(action: InviteCardAction): Promise<void>;
}

export function createInviteCardController(
  dependencies: InviteCardControllerDependencies,
): InviteCardController {
  const { link, previews } = dependencies;
  const store = createStore<InviteCardStoreState>()(() => ({
    answer: previews.peek(link),
    busy: false,
  }));
  // Bumped when the card is watched and when it stops being: an answer belongs to one watching.
  let watching = 0;
  let live = false;
  let looking = false;
  let request = 0;
  const current = () => live && dependencies.current?.() !== false;

  return {
    store,
    watch() {
      watching += 1;
      const mine = watching;
      live = true;
      return () => {
        if (mine !== watching) return;
        live = false;
        watching += 1;
        request += 1;
        looking = false;
        store.setState({ busy: false });
      };
    },
    async press(action) {
      if (looking || !current()) return;
      looking = true;
      const mine = watching;
      const ticket = ++request;
      store.setState({ busy: true });
      // Every press is the reader asking; even Join and Try again may dial the link's device.
      const answer = await previews.load(link, true, true).then(
        (preview): InviteAnswer => preview,
        (): InviteAnswer => "failed",
      );
      if (mine !== watching || ticket !== request || !current()) return;
      looking = false;
      store.setState({ answer, busy: false });
      const effect = inviteEffect(action, answer);
      if (effect.kind === "openSpace") dependencies.openSpace(effect.spaceId);
      else if (effect.kind === "prefillJoin") dependencies.prefillJoin();
    },
  };
}
