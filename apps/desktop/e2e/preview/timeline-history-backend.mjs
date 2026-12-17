import { accountId, channelId, spaceId } from "./ids.mjs";
import { messageRecord, withReplies } from "./scoped-state.mjs";

export const HISTORY_SIZE = 2_050;
export const HISTORY_PEER = accountId("kenji");
export const HISTORY_SPACE = spaceId("tokyo");
export const HISTORY_CHANNEL = channelId("tokyo", "general");

const image = { file: "timeline-test.png", type: "image/png", bytes: 12_000, state: "available" };

export function seedTimelineHistory(world) {
  const entries = Array.from({ length: HISTORY_SIZE }, (_, index) => {
    const long = index % 11 === 3;
    return {
      own: index % 7 >= 4,
      minutes: HISTORY_SIZE - index,
      text: `TEST history ${index + 1}${long ? ` — ${"A deliberately wrapped line of fixture text. ".repeat(12)}` : ""}`,
      attachments: index % 17 === 4 ? [image] : [],
      replyTo: index % 13 === 5 ? index - 3 : undefined,
      reactions: index % 9 === 6 ? [["👍", 2, false]] : [],
    };
  });
  world.timelineHistory = true;
  world.directMessages[HISTORY_PEER] = {
    readThrough: HISTORY_SIZE,
    messages: entries.map(({ own, minutes, text, attachments, replyTo }) =>
      [own ? "out" : "in", minutes, text, attachments, replyTo]),
  };
  world.dmReactions = {
    ...world.dmReactions,
    [HISTORY_PEER]: entries.map(({ reactions }) => reactions.map(([emoji, count, reactedByMe]) =>
      ({ emoji, count, reactedByMe }))),
  };
  const channel = world.spaces.find((space) => space.spaceId === HISTORY_SPACE)
    .channels.find((candidate) => candidate.channelId === HISTORY_CHANNEL);
  const spec = entries.map(({ own, minutes, text, attachments, replyTo, reactions }) =>
    [own ? world.localKey : "aiko", minutes, text, { attachments, replyTo, reactions }]);
  channel.messages = withReplies(
    spec.map((entry, index) => messageRecord("tokyo", "general", world.localKey, index, entry)),
    spec,
    world.localKey,
  );
  channel.unreadCount = 0;
}

// Hold an older response only when the browser is taking a before/after measurement.
export function timelineHistoryProbe(direct, scoped) {
  let cursor = null;
  let reads = 0;
  let release = null;
  let held = false;
  return {
    status: () => ({ cursor, reads, pending: release !== null }),
    holdOlder() { held = true; },
    releaseOlder() {
      held = false;
      release?.();
      release = null;
    },
    async beforeRead(command, args) {
      const older = command === "get_conversation_page" && args.peerAccountId === HISTORY_PEER
        ? args.beforeSeq
        : command === "scoped_channel_messages" && args.channelId === HISTORY_CHANNEL ? args.before : null;
      if (older == null) return;
      cursor = older;
      reads += 1;
      if (held) await new Promise((resolve) => { release = resolve; });
    },
    receive(kind, text) {
      if (kind === "dm") direct.receiveTimelineMessage(HISTORY_PEER, text);
      else scoped.receiveTimelineMessage(HISTORY_SPACE, HISTORY_CHANNEL, text);
    },
  };
}
