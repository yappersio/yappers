// What a click on a system notification does once the window is forward (test round 1, T5
// follow-up). Pure: what the device knows now goes in, and the action to take comes out through
// `NoticeTargetActions`, so the rules are tested without a router.
//   - While the app is locked the window shows the lock screen and no conversation: nothing opens.
//   - A conversation that is gone -- the Space left or archived, the channel deleted, the friend
//     removed, the request withdrawn -- is not opened; the person is told so, instead of the click
//     doing nothing.
//   - What the device does not know yet (a Space list or a channel list not loaded) is opened: the
//     scene loads its own data and says what it finds.
//   - A person's notification opens the People page, with their profile beside it once they are a
//     friend; a request still waiting (or a person blocked since) has no profile to show.
//   - Opening what is already open is nothing at all (the travel actions see to that), so a double
//     click, or a click on the notification of the conversation in view, is harmless.

import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedChannelSummary, ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import type { NoticeTarget } from "./noticeTarget";

/** What the device knows when the click arrives. */
export interface NoticeTargetFacts {
  /** The app is locked behind its password. */
  locked: boolean;
  /** The signed-in account's contacts. */
  contacts: readonly ContactSnapshot[];
  /** The Spaces the device listed, or `null` before it has. */
  spaces: readonly ScopedSpaceSummary[] | null;
  /** A Space's channels, or `null` before the device has listed them. */
  channelsOf(spaceId: string): readonly ScopedChannelSummary[] | null;
}

export interface NoticeTargetActions {
  /** `thread`, a thread's anchor, opens that thread beside the channel. */
  openChannel(spaceId: string, channelId: string, thread?: string): void;
  openDirect(peerAccountId: string): void;
  /** The People page with this friend's profile beside it. */
  openFriend(accountId: string): void;
  /** The People page, for a person who has no profile to show yet. */
  openPeople(): void;
  /** Tells the person the conversation their notification named is gone. */
  unavailable(): void;
}

/** `held`: the app is locked and nothing opened; `gone`: the conversation is gone. */
export type NoticeTargetOutcome = "opened" | "gone" | "held";

function contactOf(facts: NoticeTargetFacts, accountId: string): ContactSnapshot | undefined {
  return facts.contacts.find((contact) => contact.accountId === accountId);
}

function isReachable(target: NoticeTarget, facts: NoticeTargetFacts): boolean {
  switch (target.kind) {
    case "channel": {
      if (facts.spaces !== null) {
        const space = facts.spaces.find((candidate) => candidate.spaceId === target.spaceId);
        if (space === undefined || !space.isMember || space.archived) return false;
      }
      const channels = facts.channelsOf(target.spaceId);
      return (
        channels === null || channels.some((channel) => channel.channelId === target.channelId)
      );
    }
    case "direct":
      return contactOf(facts, target.peerAccountId)?.state === "accepted";
    case "person":
      return contactOf(facts, target.accountId) !== undefined;
  }
}

export function openNoticeTarget(
  target: NoticeTarget,
  facts: NoticeTargetFacts,
  actions: NoticeTargetActions,
): NoticeTargetOutcome {
  if (facts.locked) return "held";
  if (!isReachable(target, facts)) {
    actions.unavailable();
    return "gone";
  }
  switch (target.kind) {
    case "channel":
      if (target.thread === undefined) actions.openChannel(target.spaceId, target.channelId);
      else actions.openChannel(target.spaceId, target.channelId, target.thread);
      break;
    case "direct":
      actions.openDirect(target.peerAccountId);
      break;
    case "person":
      if (contactOf(facts, target.accountId)?.state === "accepted") {
        actions.openFriend(target.accountId);
      } else {
        actions.openPeople();
      }
      break;
  }
  return "opened";
}
