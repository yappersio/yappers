import { accountId, channelId, spaceId } from "./ids.mjs";
import { messageRecord, withReplies } from "./scoped-state.mjs";

export const HISTORY_SIZE = 2_050;
export const HISTORY_PEER = accountId("kenji");
export const HISTORY_DM_QUOTE = 2047;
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
  let completed = 0;
  let newerCompleted = 0;
  let releaseOlder = null;
  let releaseNewer = null;
  let failQuote = null;
  let holdOlder = false;
  let holdNewer = false;
  let heldQuoteId = null;
  let holdTail = false;
  let holdSend = false;
  let failTail = null;
  let releaseSend = null;
  let capturedTailKind = null;
  let releaseCapturedTail = null;
  return {
    status: () => ({ cursor, reads, completed, newerCompleted, pending: releaseOlder !== null,
      newerPending: releaseNewer !== null, quotePending: failQuote !== null,
      tailPending: failTail !== null, sendPending: releaseSend !== null, capturedTailPending: releaseCapturedTail !== null }),
    holdOlder() { holdOlder = true; },
    holdNewer() { holdNewer = true; },
    holdTail() { holdTail = true; },
    holdSend() { holdSend = true; },
    holdCapturedTail(kind = "newest") { capturedTailKind = kind; },
    releaseCapturedTail() {
      releaseCapturedTail?.();
      releaseCapturedTail = null;
    },
    failTail() {
      failTail?.({ code: "backend_unavailable" });
      failTail = null;
    },
    releaseSend() {
      releaseSend?.();
      releaseSend = null;
    },
    holdQuote() {
      heldQuoteId = direct.redirectTimelineReply(HISTORY_PEER, HISTORY_DM_QUOTE, 100);
    },
    failQuote() {
      heldQuoteId = null;
      failQuote?.({ code: "message_history_failed" });
      failQuote = null;
    },
    releaseOlder() {
      holdOlder = false;
      releaseOlder?.();
      releaseOlder = null;
    },
    releaseNewer() {
      holdNewer = false;
      releaseNewer?.();
      releaseNewer = null;
    },
    async beforeRead(command, args) {
      if (holdSend && (command === "send_direct_message" || command === "scoped_send_message")) {
        holdSend = false;
        await new Promise((resolve) => { releaseSend = resolve; });
      }
      const newest = command === "get_conversation_page" && args.peerAccountId === HISTORY_PEER && args.beforeSeq == null ||
        command === "scoped_channel_messages" && args.channelId === HISTORY_CHANNEL && args.before == null;
      if (holdTail && newest) {
        holdTail = false;
        await new Promise((_, reject) => { failTail = reject; });
      }
      if (heldQuoteId !== null && command === "get_conversation_page_around" &&
          args.peerAccountId === HISTORY_PEER && args.deliveryId === heldQuoteId) {
        await new Promise((_, reject) => { failQuote = reject; });
      }
      const older = command === "get_conversation_page" && args.peerAccountId === HISTORY_PEER
        ? args.beforeSeq
        : command === "scoped_channel_messages" && args.channelId === HISTORY_CHANNEL ? args.before : null;
      if (older == null) {
        const around = command === "get_conversation_page_around" && args.peerAccountId === HISTORY_PEER ||
          command === "scoped_channel_messages_around" && args.channelId === HISTORY_CHANNEL;
        if (!around) return null;
        if (holdNewer) await new Promise((resolve) => { releaseNewer = resolve; });
        return "newer";
      }
      cursor = older;
      reads += 1;
      if (holdOlder) await new Promise((resolve) => { releaseOlder = resolve; });
      return "older";
    },
    async afterRead(command, args, result) {
      const latestPage = capturedTailKind === "newest" && command === "get_conversation_page" && args.beforeSeq == null;
      const finalAround = capturedTailKind === "around" && command === "get_conversation_page_around" && result.hasNewer === false;
      if (args.peerAccountId === HISTORY_PEER && (latestPage || finalAround)) {
        capturedTailKind = null;
        await new Promise((resolve) => { releaseCapturedTail = resolve; });
      }
    },
    completedRead(direction) {
      if (direction === "older") completed += 1;
      if (direction === "newer") newerCompleted += 1;
    },
    receive(kind, text) {
      if (kind === "dm") direct.receiveTimelineMessage(HISTORY_PEER, text);
      else scoped.receiveTimelineMessage(HISTORY_SPACE, HISTORY_CHANNEL, text);
    },
  };
}
