import { groupNotificationsSilent } from "./groupNotificationPolicy";
import { beginChannelLook } from "./channelLookActivity";
import { isChannelMuted, isSpaceMuted } from "./notificationPreferences";
import { groupDataSnapshot } from "../../features/groups/groupData";
import { contactNamer, groupLabel } from "../../features/groups/groupMembers";
import { readChatPreferences } from "../../features/groups/chatPreferences";
// New messages in Space channels (plan slice T5). Each `spaceChannel` invalidation names a channel
// whose messages, reactions, pins or voice presence changed; the watcher reads the channel's newest
// page, tells the new messages of other people from what it saw before (`channelMessages.ts`),
// asks the rules whether the reader should hear of it (`notificationDecision.ts`) and delivers.
// A voice channel carries no messages and is left to the voice watcher; a channel that is
// silenced (Do Not Disturb, a mute, everything switched off) is not even read, and read afresh
// the next time it counts. A `full` invalidation names no channel, so once a run of them is over
// the watcher reads again each channel it has already looked at, a few at a time, the most
// recently looked at first.

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import type { ScopedChannelSummary, ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import type { InvalidationScope } from "../../bridge/stateEvents";
import { CatchUpQueue, CoalescingTimer } from "../../features/messages/catchUpQueue";
import { chatLockIsLocked } from "../../features/chatLock/chatLockStore";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelsKey,
  scopedMembersKey,
} from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import {
  scopedAuthor,
  scopedBlockedAuthors,
  scopedExcerpt,
  scopedMemberNames,
} from "../../features/scopedSpaces/scopedTimelineAdapter";
import { rememberBounded } from "./boundedMemory";
import { logSuppressed } from "./notificationGateLog";
import { detectNewChannelMessages, RECENT_MESSAGE_MS, type ChannelSeen } from "./channelMessages";
import { mentionsAny } from "./mentions";
import { channelIsSilent, decideChannelMessage } from "./notificationDecision";
import {
  learnSpaceMemberTotal,
  notificationLevelsStore,
  spaceNotificationLevel,
} from "./notificationLevels";
import { chatLockedNotice, channelNotice } from "./notificationText";
import { readReadyAccount } from "./readAccount";
import type { Watcher, WatcherContext } from "./watcherContext";

/** The channels whose seen messages are remembered at once. */
const MAX_WATCHED_CHANNELS = 512;

interface ChannelFacts {
  space: ScopedSpaceSummary | null;
  channel: ScopedChannelSummary | null;
}

export function createChannelWatcher(context: WatcherContext): Watcher {
  const { deps } = context;
  const seen = new Map<string, ChannelSeen>();
  /** F3: when each channel was last read, and a trailing read asked for meanwhile. */
  const lastLook = new Map<string, number>();
  const trailing = new Map<string, ReturnType<typeof setTimeout>>();
  const LOOK_GAP_MS = 500;
  /** Channels a mention arrived in that no look has read yet: looks at one channel are shared. */
  const mentioned = new Set<string>();

  function readFacts(spaceId: string, channelId: string): ChannelFacts {
    const entries = deps.queryStore.getState().entries;
    const list = entries[SCOPED_SPACE_LIST_KEY];
    const channels = entries[scopedChannelsKey(spaceId)];
    return {
      space:
        list?.kind === "spaceList"
          ? (list.spaces.find((space) => space.spaceId === spaceId) ?? null)
          : null,
      channel:
        channels?.kind === "channels"
          ? (channels.channels.find((channel) => channel.channelId === channelId) ?? null)
          : null,
    };
  }

  /** The names the reader is mentioned by in this Space: the profile name and the Space's own. */
  function ownNames(spaceId: string, profileName: string | null): (string | null)[] {
    const members = deps.queryStore.getState().entries[scopedMembersKey(spaceId)];
    const localName = members?.kind === "members" ? scopedMemberNames(members.members).get(context.accountId) : null;
    return [profileName, localName ?? null];
  }

  async function evaluate(
    spaceId: string,
    channelId: string,
    observed: () => void,
    mentionsReader: boolean,
  ): Promise<void> {
    const key = `${spaceId}/${channelId}`;
    if (
      isSpaceMuted(context.preferences(), spaceId) ||
      isChannelMuted(context.preferences(), spaceId, channelId) ||
      (!deps.emit && channelIsSilent(context.preferences(), { spaceId, channelId }))
    ) {
      seen.delete(key);
      return;
    }
    // F3: a Space set to nothing is never read, whatever changed in it.
    const earlyLevel = spaceNotificationLevel(
      context.preferences(),
      notificationLevelsStore.getState(),
      spaceId,
    );
    if (earlyLevel === "nothing") {
      logSuppressed("channelMessage", "level_nothing");
      seen.delete(key);
      return;
    }
    // F3 completion: at mentions level the backend's flag says whether a page is worth reading.
    if (earlyLevel === "mentions" && !mentionsReader) {
      logSuppressed("mention", "level_mentions");
      return;
    }
    let facts = readFacts(spaceId, channelId);
    if (facts.channel === null) {
      // A channel created a moment ago is not in the cached list yet.
      await deps.refreshChannels(spaceId);
      if (!context.active()) return;
      facts = readFacts(spaceId, channelId);
    }
    const { space, channel } = facts;
    const group =
      groupDataSnapshot().accountId === context.accountId
        ? groupDataSnapshot().groups.find(
            (g) => g.groupId === spaceId && g.textChannelId === channelId,
          )
        : null;
    if (groupNotificationsSilent(group, readChatPreferences(context.accountId).muted)) {
      logSuppressed("channelMessage", "group_silent");
      return;
    }
    // A forum's main timeline holds only its posts' first messages: a new post is news.
    if (channel === null || (channel.channelType !== "text" && channel.channelType !== "forum")) return;
    if (space !== null && (!space.isMember || space.archived)) return;

    const page = await deps.fetchChannelMessages(spaceId, channelId);
    const account = readReadyAccount(deps.canonical, context.accountId);
    if (!context.active() || account === null) return;
    // #173: a locked group's page carries no content, but its ids and times still say what is
    // news; the notice is the content-free one.
    const chatLocked = chatLockIsLocked(`group:${spaceId}`);
    const nowMs = deps.environment.now();
    const previous = seen.get(key)?.ids;
    const result = detectNewChannelMessages({
      seen: seen.get(key),
      page,
      localAccountId: context.accountId,
      blockedAuthors: scopedBlockedAuthors(account.contacts),
      nowMs,
    });
    rememberBounded(seen, key, result.seen, MAX_WATCHED_CHANNELS);
    const lockedFresh = chatLocked
      ? (previous === undefined
          ? (page[0] !== undefined && page[0].authorAccountId !== context.accountId &&
              !page[0].blockedAuthor && nowMs - page[0].createdAtMs <= RECENT_MESSAGE_MS ? [page[0]] : [])
          : page.filter((message) => message.authorAccountId !== context.accountId &&
              !message.blockedAuthor && !previous.has(message.messageId) &&
              nowMs - message.createdAtMs <= RECENT_MESSAGE_MS))
      : null;
    const fresh = lockedFresh ?? result.fresh;
    // Late-synced history leaves the channel to the mention catch-up rather than counting as live.
    if (!result.late) observed();
    else logSuppressed("channelMessage", "late_history");
    if (fresh.length === 0) return;

    const names = ownNames(spaceId, account.displayName);
    // An unnamed group goes by its members' names, as the list names it.
    const groupName = group
      ? groupLabel(group, contactNamer(account.contacts), deps.environment.copy().untitledGroup)
      : null;
    // A reply to one of the reader's own messages mentions it too (test round 1, T20), as a
    // Discord reply pings the author it answers. A newcomer on probation mentions nobody (6e E3).
    const mentions = (message: ScopedMessage) =>
      message.newcomer !== true &&
      (message.mentionsMe === true ||
        message.roleMention === true ||
        message.replyTo?.mentionsReader === true ||
        (message.content.kind === "available" && mentionsAny(message.content.text ?? "", names)));
    // The notice tells of the message that mentions the reader, else of the newest one.
    const subject = fresh.find(mentions) ?? fresh[0];
    const mention = mentions(subject);
    // A Space's default level follows its member count (P-PRESENCE-SCALE section 4).
    await learnSpaceMemberTotal(spaceId);
    if (!context.active()) return;
    const delivery = decideChannelMessage(
      context.preferences(),
      context.attention(),
      { spaceId, channelId },
      mention,
      spaceNotificationLevel(context.preferences(), notificationLevelsStore.getState(), spaceId),
    );
    if (delivery === null && !deps.emit) return;
    const level = spaceNotificationLevel(
      context.preferences(),
      notificationLevelsStore.getState(),
      spaceId,
    );
    if (level === "nothing" || (level === "mentions" && !mention)) {
      logSuppressed(mention ? "mention" : "channelMessage", `level_${level}`);
      return;
    }
    const members = deps.queryStore.getState().entries[scopedMembersKey(spaceId)];
    for (const message of deps.emit ? [...fresh].reverse() : [subject]) {
      const messageMention = mentions(message);
      if (!messageMention && message !== subject) continue;
      if (level === "mentions" && !messageMention) continue;
      const messageDelivery = decideChannelMessage(
        context.preferences(),
        context.attention(),
        { spaceId, channelId },
        messageMention,
        level,
      );
      const author = scopedAuthor(message.authorAccountId, {
        localAccountId: context.accountId,
        localName: account.displayName,
        youLabel: "",
        contacts: account.contacts,
        memberNames: scopedMemberNames(members?.kind === "members" ? members.members : []),
      });
      context.deliver(
        message === subject
          ? context.messageDelivery(
              messageDelivery,
              message.createdAtMs,
              message.receivedAtMs ?? null,
              { kind: "channel", spaceId, channelId },
            )
          : { toast: false, sound: null },
        {
          ...(chatLockIsLocked(`group:${spaceId}`)
            ? chatLockedNotice(
                deps.environment.copy(),
                { kind: "channel", spaceId, channelId },
                deps.environment.chatLockCopy?.(),
              )
            : channelNotice(deps.environment.copy(), {
                spaceName: groupName ?? space?.name ?? null,
                channelName: groupName ?? channel.name,
                // Without a known name, show the text without an id prefix.
                sender: author.kind === "id" ? null : author.name,
                text: scopedExcerpt(message),
                mention: messageMention,
                showContent: context.preferences().showContent,
              })),
          target: { kind: "channel", spaceId, channelId },
        },
        {
          id: `channel:${spaceId}:${channelId}:${message.createOperationId}`,
          kind: message.roleMention
            ? "roleMention"
            : message.replyTo?.mentionsReader
              ? "reply"
              : messageMention
                ? "mention"
                : "channelMessage",
          at: message.createdAtMs,
          actor: author.kind === "id" ? "" : author.name,
          context: channel.name,
          source: {
            type: "channel",
            space: spaceId,
            channel: channelId,
            message: message.createOperationId,
            createdAt: message.createdAtMs,
          },
          ext: { actorId: message.authorAccountId },
        },
      );
    }
    return;
  }

  // The channels already looked at, the most recent one first: `seen` keeps them in the order of
  // their last look, and the queue reads equal ranks in the order they were added.
  const catchUp = new CatchUpQueue(
    (key) => {
      const slash = key.indexOf("/");
      // A full event names no channel: read each watched channel even at mentions level.
      return look(key.slice(0, slash), key.slice(slash + 1), true, true);
    },
    () => 0,
  );

  /** One look at a channel, shared with the look an event of its own asks for. */
  function look(
    spaceId: string,
    channelId: string,
    paced = false,
    mentionsReader = false,
  ): Promise<void> {
    const key = `channel:${spaceId}/${channelId}`;
    const now = Date.now();
    const last = lastLook.get(key);
    if (paced && last !== undefined && now - last < LOOK_GAP_MS) {
      // F3: catch-up reads one channel per half second; a trailing read catches up.
      if (!trailing.has(key)) {
        const timer = setTimeout(() => {
          trailing.delete(key);
          if (context.active()) catchUp.add([`${spaceId}/${channelId}`]);
        }, LOOK_GAP_MS - (now - last));
        trailing.set(key, timer);
      }
      return Promise.resolve();
    }
    lastLook.set(key, now);
    if (mentionsReader) mentioned.add(key);
    return context
      .coalesce(key, async () => {
        const finish = beginChannelLook(context.accountId, `${spaceId}/${channelId}`);
        let observed = false;
        try {
          await evaluate(spaceId, channelId, () => {
            observed = true;
          }, mentioned.delete(key));
        } finally {
          finish(observed);
        }
      })
      .catch(() => undefined);
  }

  const gather = new CoalescingTimer(() => catchUp.add([...seen.keys()].reverse()));

  return {
    scopes(scopes: readonly InvalidationScope[]) {
      for (const scope of scopes) {
        if (scope.kind === "spaceChannel") {
          void look(scope.spaceId, scope.channelId, false, scope.mentionsReader === true);
        }
      }
    },
    full() {
      gather.poke();
    },
    start() {
      catchUp.setOpen(true);
      return () => {
        gather.cancel();
        catchUp.setOpen(false);
        for (const timer of trailing.values()) clearTimeout(timer);
        trailing.clear();
        lastLook.clear();
        seen.clear();
      };
    },
  };
}
