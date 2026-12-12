// Direct messages, network activity and content-provider settings for the
// existing (non-scoped) commands. Each friend has a history of its own:
// `[direction, minutesAgo, text, files?]`, oldest first, and how far the local
// account has read it. `files` (test round 1, T29h) are the files the DM
// carries, made by `file()`: their state is how the local device holds them
// (`available`, `not_downloaded`, `downloading`, or `failed` with its code).
// A friend's device that is away (Mert, Sofia) fails every fetch of theirs.

import { accountId, hexId, minutesAgo } from "../ids.mjs";
import { LOCAL_DEVICE_ID } from "./people.mjs";

/** A file of a DM: `state` is how this device holds it; a `failed` one names the code it failed with. */
function file(name, type, bytes, state, failure = null) {
  return { file: name, type, bytes, state, failure };
}

/** `count` DMs with one file each, newest last: a long shared-content list to page through. */
function manyFiles(count, firstMinutes) {
  const kinds = [
    ["poster", "image/jpeg", "jpg", 812_440],
    ["script", "application/pdf", "pdf", 264_118],
    ["stills", "image/png", "png", 1_204_991],
    ["notes", "text/plain", "txt", 3_210],
  ];
  return Array.from({ length: count }, (_unused, index) => {
    const [label, type, extension, bytes] = kinds[index % kinds.length];
    return [
      index % 2 === 0 ? "in" : "out",
      firstMinutes - index,
      index % 5 === 0 ? `Attached: ${label} ${index + 1}` : "",
      [file(`${label}-${String(index + 1).padStart(2, "0")}.${extension}`, type, bytes + index * 137, index % 3 === 0 ? "available" : "not_downloaded")],
    ];
  });
}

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
    readThrough: 12,
    messages: [
      ["in", 4000, "Sending you the scans from the Shibuya roll"],
      [
        "in",
        3999,
        "",
        [
          file("shibuya-roll-01.jpg", "image/jpeg", 2_481_337, "available"),
          file("shibuya-roll-02.jpg", "image/jpeg", 1_930_552, "not_downloaded"),
        ],
      ],
      ["out", 3990, "These are gorgeous"],
      ["in", 3980, "Pick your favourite, I'll make you a print"],
      ["out", 3970, "The one with the umbrellas, obviously"],
      ["in", 3960, "Good eye"],
      [
        "in",
        700,
        "Contact sheet and the print order form",
        [
          file("contact-sheet.pdf", "application/pdf", 3_402_118, "downloading"),
          file(
            "print-order.xlsx",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            48_331,
            "failed",
            "dm_attachment_sender_unreachable",
          ),
        ],
      ],
      [
        "out",
        690,
        "Thanks! The lab I use is https://prints.example.com/lab?ref=hub",
        [file("lab-price-list.txt", "text/plain", 1_204, "available")],
      ],
      [
        "in",
        60,
        "And a video of the develop process: https://video.example.com/watch/develop-c41",
        [file("develop-c41.mp4", "video/mp4", 48_200_113, "not_downloaded")],
      ],
      // A JPEG named .jfif with the old progressive JPEG type, as Windows saves some photos (test 0.0.1 #8).
      ["out", 45, "Wow. Sending my layout back", [file("layout-24deb4.jfif", "image/pjpeg", 209_100, "available")]],
      ["in", 20, "Perfect. The preview site is https://preview.example.com/kenji/shibuya-roll", null, null, { forwarded: true }],
      ["in", 19, "Also see https://film.example.com/c41-guide (page 4 has the times)"],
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
      // One file of every kind the message column draws (test 0.0.1 #105).
      ["in", 60, "Bosphorus at golden hour", [
        file("bosphorus-golden-hour-from-the-ferry-to-kadikoy-original-scan.jpg", "image/jpeg", 1_412_007, "available"),
      ]],
      ["in", 58, "", [file("ferry-wake-timelapse.webm", "video/webm", 3_120_554, "available")]],
      ["in", 57, "The tea garden recording and my notes", [
        file("cay-bahcesi-ambience-recording.mp3", "audio/mpeg", 1_204_331, "available"),
        file("breakfast-places-cihangir.txt", "text/plain", 2_048, "available"),
        file("istanbul-trip-photos-2026-originals.zip", "application/zip", 18_403_221, "not_downloaded"),
      ]],
      ["in", 56, "", [
        file("galata-tower.jpg", "image/jpeg", 2_204_331, "available"),
        file("karakoy-street-food.jpg", "image/jpeg", 1_904_007, "not_downloaded"),
        file("moda-sunset.jpg", "image/jpeg", 1_604_552, "available"),
      ]],
      ["in", 55, "", [
        file("ferry-schedule-2026.pdf", "application/pdf", 3_402_118, "downloading"),
        file("ferry-route-map.png", "image/png", 734_912, "failed", "dm_attachment_sender_unreachable"),
        file("recipes-menemen.txt", "text/plain", 1_204, "failed", "dm_attachment_sender_unreachable"),
      ]],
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
    readThrough: 78,
    messages: [
      ["in", 800, "Film Club this Friday, you in?"],
      ["out", 790, "Yes! Which film?"],
      ["in", 780, "In the Mood for Love. Bring tissues"],
      // The posters, scripts and stills of the club's year: a long list for the shared-content panel.
      ...manyFiles(75, 700),
    ],
  },
};

function activityItem(index, peerKey, direction, state, minutes, packetKind = "generic") {
  const createdAtMs = minutesAgo(minutes);
  const terminal = state === "received" || state === "sent" || state === "failed";
  return {
    deliveryId: hexId(`preview-delivery-${index}`).slice(0, 32),
    packetId: hexId(`preview-packet-${index}`),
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
            mailboxStored: false,
          },
    issue: { reason: "none", source: "unknown", retryAvailable: false, cancelAvailable: false,
      needsUserAction: false, recovery: "none" },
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
    networkSignal: "allowed",
    batterySignal: "unknown",
    ciphertextBytes: 48_234_496,
    contentCount: 37,
    freeDiskBytes: 16_106_127_360,
    ownCiphertextBytes: 9_437_184,
    ownContentCount: 6,
    receivedCiphertextBytes: 0,
    receivedContentCount: 0,
    decision: "allowed",
  };
}
