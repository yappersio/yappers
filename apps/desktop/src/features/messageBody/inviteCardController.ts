// What a Space invitation card does with its answers, apart from React (test round 1, T7). Join
// never waits for a preview: it acts at once on the answer in hand -- the Space opens when the
// reader is known to be in it, else the join screen opens with the link filled in (the reader's
// own Join there redeems it, and refuses a link that ran out). Load preview, Try again and Open
// first look afresh (`press`) and only then act on what the look finds, never on what the card
// showed a while ago:
//  - Open, and the reader is in the Space now (joined meanwhile, here or on another device): the
//    Space opens;
//  - anything else (expired, revoked, not for this account, invalid, nobody answered, the look
//    itself failed): the card shows the new state and nothing else happens.
// Merely showing the row dials nothing; the card itself decides when a look is asked for (a
// press, or `autoLoad` for an invite a friend sent: `SpaceInviteCard.tsx`). A press is the reader
// asking (user-asked: it may dial the link's own addresses and relays, never a private address,
// M-06); `autoLoad` is not, and names the friend instead: the backend then looks only at a link
// one of that friend's own devices answers, through the route direct messages already take to it
// (never the link's own relays or addresses), and answers needsClick for any other link, for
// which the card offers Load preview.
// One look at a time: a look press
// while a look is under way does nothing. Answers, and the action a press leads to, are dropped
// once the card has left the screen (`watch`'s stop).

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

/** The effect of a look press (`action`) when a fresh look says `answer` (pure). */
export function inviteEffect(action: Exclude<InviteCardAction, "join">, answer: InviteAnswer): InviteEffect {
  if (answer === "failed") return { kind: "stay" };
  // Load preview and Try again only ask the link for its details; the card shows them, acts on none.
  if (action !== "open") return { kind: "stay" };
  if (answer.status === "alreadyMember" && answer.spaceId !== null) {
    return { kind: "openSpace", spaceId: answer.spaceId };
  }
  return { kind: "stay" };
}

/** What Join does with the answer in hand, if any (pure): it never waits for a look. */
export function joinEffect(answer: InviteAnswer | null): InviteEffect {
  if (answer !== null && answer !== "failed" && answer.status === "alreadyMember" && answer.spaceId !== null) {
    return { kind: "openSpace", spaceId: answer.spaceId };
  }
  return { kind: "prefillJoin" };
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
  /**
   * A look nobody asked for (an invite the friend `fromFriend` sent): never user-asked, never acts
   * on the answer.
   */
  autoLoad(fromFriend: string): Promise<void>;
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
    async autoLoad(fromFriend) {
      await look(null, fromFriend);
    },
    async press(action) {
      if (action === "join") {
        if (!current()) return;
        const effect = joinEffect(store.getState().answer);
        if (effect.kind === "openSpace") dependencies.openSpace(effect.spaceId);
        else if (effect.kind === "prefillJoin") dependencies.prefillJoin();
        return;
      }
      await look(action);
    },
  };

  // One look at a time. A press (`action` set) is the reader asking; an auto look (null) is not.
  async function look(action: Exclude<InviteCardAction, "join"> | null, fromFriend: string | null = null): Promise<void> {
    if (looking || !current()) return;
    looking = true;
    const mine = watching;
    const ticket = ++request;
    store.setState({ busy: true });
    const answer = await previews.load(link, true, action !== null, fromFriend).then(
      (preview): InviteAnswer => preview,
      (): InviteAnswer => "failed",
    );
    if (mine !== watching || ticket !== request || !current()) return;
    looking = false;
    store.setState({ answer, busy: false });
    if (action === null) return;
    const effect = inviteEffect(action, answer);
    if (effect.kind === "openSpace") dependencies.openSpace(effect.spaceId);
    else if (effect.kind === "prefillJoin") dependencies.prefillJoin();
  }
}
