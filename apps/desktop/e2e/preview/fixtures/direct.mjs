// Direct messages, network activity and content-provider settings for the
// existing (non-scoped) commands. Each friend has a history of its own:
// `[direction, minutesAgo, text]`, oldest first, and how far the local
// account has read it.

import { accountId, minutesAgo } from "../ids.mjs";
import { LOCAL_DEVICE_ID } from "./people.mjs";

export const DIRECT_MESSAGES = {
  aiko: {
    readThrough: 11,
    messages: [
      ["in", 3000, "Hey! Are you coming to Kamakura?"],
      ["out", 2990, "Wouldn't miss it"],
      ["in", 2980, "Great. Can you be in charge of snacks for the train?"],
      ["out", 2970, "Onigiri and too many Pocky boxes, got it"],
      ["in", 1500, "Also, the karaoke place needs a card for the deposit"],
      ["out", 1490, "I'll put it on mine, we can settle later"],
      ["in", 1480, "You're a hero"],
      ["in", 700, "Did you see Kenji's crossing photo?"],
      ["out", 690, "It's going on my wall"],
      ["in", 300, "Quick one: do you still have my umbrella from last week?"],
      ["out", 295, "Yes! Bringing it Saturday"],
      ["in", 20, "Perfect. And the IC cards are in the blue envelope"],
      ["in", 19, "Top drawer, left side"],
    ],
  },
  kenji: {
    readThrough: 4,
    messages: [
      ["in", 4000, "Sending you the scans from the Shibuya roll"],
      ["out", 3990, "These are gorgeous"],
      ["in", 3980, "Pick your favourite, I'll make you a print"],
      ["out", 3970, "The one with the umbrellas, obviously"],
      ["in", 3960, "Good eye"],
    ],
  },
  elif: {
    readThrough: 6,
    messages: [
      ["in", 5000, "Selam! Istanbul'a ne zaman d\u00f6n\u00fcyorsun?"],
      ["out", 4990, "Probably December, for the holidays"],
      ["in", 4980, "S\u00fcper, we should do a breakfast in Cihangir"],
      ["out", 4970, "Menemen and endless tea, deal"],
      ["in", 900, "Also my cousin wants to join the Tokyo Space"],
      ["out", 890, "Send her the join link from the Space settings"],
      ["in", 880, "Done, she requested to join"],
      ["in", 870, "Te\u015fekk\u00fcrler!"],
    ],
  },
  ada: {
    readThrough: 3,
    messages: [
      ["in", 2000, "Can you review the voice relay PR today?"],
      ["out", 1990, "On it after lunch"],
      ["out", 1700, "Left two comments, looks good otherwise"],
      ["in", 1690, "Thanks, merging after CI"],
    ],
  },
  lina: {
    readThrough: 2,
    messages: [
      ["in", 800, "Film Club this Friday, you in?"],
      ["out", 790, "Yes! Which film?"],
      ["in", 780, "In the Mood for Love. Bring tissues"],
    ],
  },
};

function activityItem(index, peerKey, direction, state, minutes, packetKind = "generic") {
  const createdAtMs = minutesAgo(minutes);
  const terminal = state === "received" || state === "sent" || state === "failed";
  return {
    deliveryId: `preview-delivery-${index}`,
    packetId: `preview-packet-${index}`,
    localDeviceId: LOCAL_DEVICE_ID,
    localDeviceGeneration: 1,
    direction,
    peerAccountId: accountId(peerKey),
    deliveryRevision: 1,
    packetKind,
    contentType: "text/plain; charset=utf-8",
    byteCount: 96 + index * 17,
    createdAtMs,
    state,
    localDelivery:
      direction === "incoming"
        ? null
        : {
            attemptCount: state === "retrying" ? 3 : 1,
            lastAttemptAtMs: createdAtMs + 1_000,
            nextRetryAtMs: state === "retrying" || state === "pending" ? minutesAgo(-4) : null,
            terminalAtMs: terminal ? createdAtMs + 1_200 : null,
          },
  };
}

export function previewActivity() {
  return [
    activityItem(1, "aiko", "incoming", "received", 19),
    activityItem(2, "aiko", "outgoing", "received", 295),
    activityItem(3, "elif", "outgoing", "pending", 12),
    activityItem(4, "ada", "outgoing", "retrying", 34),
    activityItem(5, "lina", "outgoing", "failed", 790),
    activityItem(6, "sam", "incoming", "received", 1440, "friend_request"),
    activityItem(7, "kenji", "incoming", "received", 3960),
  ];
}

export function previewProviderActivity() {
  return [
    {
      sequence: 2,
      occurredAtMs: minutesAgo(8),
      direction: "outbound",
      outcome: "accepted",
      byteCount: 2_482_409,
      contentIdPrefix: "3f9a1c02",
      ciphertextHashPrefix: "a41b9e77",
      endpointIdPrefix: "c0ffee12",
      authorizedPeerAccountId: accountId("kenji"),
    },
    {
      sequence: 1,
      occurredAtMs: minutesAgo(64),
      direction: "inbound",
      outcome: "rate_limited",
      byteCount: 0,
      contentIdPrefix: null,
      ciphertextHashPrefix: "5d20e4b1",
      endpointIdPrefix: null,
      authorizedPeerAccountId: null,
    },
  ];
}

export function previewContentSettings() {
  return {
    revision: 12,
    policyRevision: 2,
    enabled: true,
    paused: false,
    maxDiskBytes: 2_147_483_648,
    maxContentCount: 500,
    maxServeConcurrency: 4,
    maxUploadBytesPerSecond: 8_388_608,
    networkCondition: "allow_unknown",
    batteryCondition: "allow_unknown",
    retentionMs: 1_209_600_000,
    networkSignal: "allowed",
    batterySignal: "unknown",
    ciphertextBytes: 48_234_496,
    contentCount: 37,
    decision: "allowed",
  };
}
