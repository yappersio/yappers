// How a Space's reply quote reaches the message it answers (test round 1, T20). The Space scene
// owns the jump (`SpaceScene`'s `jump`: it loads older pages of the channel until the message is
// among them, then highlights it for two seconds, and supersedes an older jump), so it hands the
// jump to the rows below it through this context. Outside a scene (a gallery, a test) there is
// none, and a reply quote there only reads. A conversation needs no context: `showDmMessage` is
// a module.

import { createContext, useContext } from "react";

import type { ScopedJumpOutcome } from "../scopedSpaces/scopedSearchJump";

/** Brings the message created by `createOperationId` into view and highlights it. */
export type SpaceReplyJump = (createOperationId: string) => Promise<ScopedJumpOutcome>;

const SpaceReplyJumpContext = createContext<SpaceReplyJump | null>(null);

export const SpaceReplyJumpProvider = SpaceReplyJumpContext.Provider;

export function useSpaceReplyJump(): SpaceReplyJump | null {
  return useContext(SpaceReplyJumpContext);
}
