// The message body's showcase (test round 1, wave 4): a channel and a conversation whose messages
// hold every kind of text the body draws -- markup, code blocks, spoilers, quotes, links, images,
// YouTube and video cards, Space invitation cards in every state, mentions, and replies in every
// state. Only the `message-body` scenario has them (scenarios.mjs), so the other worlds and
// their screenshots stay as they were. Turkish and Arabic letters are escaped to keep the source
// ASCII.

import { accountId } from "../ids.mjs";

/** Tokyo Crew's showcase channel. */
export const MESSAGE_LAB_CHANNEL = {
  key: "message-lab",
  category: "chat",
  access: { kind: "open" },
  unread: 0,
  topic: "Every kind of message text, for looking at",
};

/** `[author, minutesAgo, text, extra]`, oldest first; `extra.replyTo` is an earlier message's index. */
function lab() {
  const messages = [];
  /** Adds a message and returns its index, for a reply to name. */
  const add = (author, minutes, text, extra) => {
    messages.push(extra === undefined ? [author, minutes, text] : [author, minutes, text, extra]);
    return messages.length - 1;
  };

  add("aiko", 400, "Formatting check: **bold**, *italic*, __underline__, ~~strike~~ and ||a spoiler|| in one line");
  add("kenji", 396, "Inline `code` and a block:\n```ts\nexport function planLegs(stops: readonly Stop[]): Leg[] {\n  const legs: Leg[] = [];\n  for (let i = 1; i < stops.length; i += 1) {\n    legs.push({ from: stops[i - 1]!, to: stops[i]! }); // walk\n  }\n  return legs;\n}\n```\nthat is the whole planner");
  add("sofia", 392, "> Bring sunscreen. Kenji, that means you.\nAgreed, especially Kenji");
  add("mert", 388, "Timetable: https://timetable.example.com/shonan and www.example.com/kamakura?day=sat (also https://en.wikipedia.org/wiki/Kamakura_(city)).");
  add("aiko", 384, "The route map: https://images.example.com/kamakura-route.png");
  add("kenji", 380, "For the train https://www.youtube.com/watch?v=dQw4w9WgXcQ");
  add("sofia", 376, "Harbour timelapse https://media.example.com/harbour-timelapse.mp4");
  add("mert", 372, "Our other crew: yapinvite1:OPENkamakuratrip0001AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");
  add("elif", 368, "yapjoin1:MEMBERtokyo0002BBBB");
  add("elif", 367, "Older links, for the states: yapinvite1:EXPIREDnightowls03CCCC yapinvite1:REVOKEDbookclub04DDDD yapinvite1:NOTFORYOU05EEEE");
  add("kenji", 360, "yapinvite1:UNREACHABLEfilmclub06FFFF");
  add("noah", 350, "@Deniz can you check the booking? and @Aiko Tanaka too");
  const mine = add("deniz", 340, "Booked for 7, under Tanaka");
  add("aiko", 336, "Thanks! Seven works for everyone", { replyTo: mine });
  const gone = add("mert", 330, null, { content: "deleted" });
  add("elif", 326, "A reply to a message that was deleted", { replyTo: gone });
  add("sofia", 322, "A reply to a message this device does not hold", { replyTo: "missing" });
  const photo = add("kenji", 318, null, {
    attachments: [{ file: "shibuya-crossing.jpg", type: "image/jpeg", bytes: 2_481_337, state: "available" }],
  });
  add("aiko", 314, "Love this one", { replyTo: photo });
  add("mert", 310, "Escapes and near misses: \\*not bold\\*, snake_case_name, 2 * 3 * 4, a_b_c and `**still code**`");
  add("sofia", 306, "A spoiler with a link ||https://images.example.com/secret.png|| stays hidden, and no preview shows");
  add("kenji", 302, "\u{645}\u{631}\u{62d}\u{628}\u{627} \u{628}\u{627}\u{644}\u{62c}\u{645}\u{64a}\u{639}, this line starts right to left\nand this second line is English again");
  add("elif", 298, "Bir b\u{fc}t\u{fc}n kod blo\u{11f}u:\n```py\ndef selam(ad):\n    return f\"Merhaba, {ad}!\"\n```");
  add("aiko", 294, "Look-alike: https://\u{43f}\u{440}\u{438}\u{43c}\u{435}\u{440}.\u{440}\u{444}/paths and https://user:secret@login.example.net/a");
  add("mert", 290, "Images: https://images.example.com/wide-panorama.png https://images.example.com/tall-poster.png https://images.example.com/broken-photo.png");
  add("sofia", 286, "**Bold link:** _https://example.com/notes_ and <https://images.example.com/no-preview.png> (no preview)");
  add("deniz", 282, "My own message with `code` and a link https://timetable.example.com/shonan", { delivery: "sent" });
  // Pictures of every shape (a `<w>x<h>` name is the source's size, preview-files.mjs) and own
  // files of every kind, each with its delivery tick (0.0.1 test #118, #120).
  const file = (name, type, bytes) => ({ file: name, type, bytes, state: "available" });
  add("deniz", 280, "A plain line: the tick sits on it");
  add("deniz", 279, null, { attachments: [file("ferry-icon-48x48.png", "image/png", 2_118)] });
  add("deniz", 278, null, { attachments: [file("chat-strip-1800x90.png", "image/png", 14_812)] });
  add("deniz", 277, "The poster for the night market", {
    attachments: [file("night-market-poster-600x1800.jpg", "image/jpeg", 402_118)] });
  add("deniz", 276, "And Uskudar in the evening", { attachments: [file("uskudar-evening.jpg", "image/jpeg", 1_812_007)] });
  add("deniz", 275, null, { attachments: [
    file("balat-stairs.jpg", "image/jpeg", 1_204_552),
    file("balat-doors.jpg", "image/jpeg", 1_304_552),
    file("balat-walk-route.pdf", "application/pdf", 802_118),
  ] });
  add("deniz", 274, null, { attachments: [file("ferry-horn.mp3", "audio/mpeg", 204_331)], delivery: "sent" });
  add("deniz", 273, null, { attachments: [file("ferry-timetable-2026.pdf", "application/pdf", 1_402_118)] });
  // The last message is the private link whose card offers Load preview (M-06), then a trusted
  // page whose title-and-poster card is #147's proof.
  add("mert", 273, "On X: https://x.com/jack");
  add("mert", 272, "A private one: yapinvite1:NEEDSCLICKsecretgarden07GGGG");
  // S35-round 5: the same open card with and without a window, for the captures.
  add("aiko", 271, "With a window: yapinvite1:OPENkamakuratrip0009IIII");
  add("mert", 270, "From the join on: yapinvite1:OPENFROMGRANTkamakuratrip0008HHHH");
  // A caption with a link over files: the caption sits above the files and the link gets the
  // same preview a text-only message gets, received and sent.
  add("kenji", 269, "The ferry thread is on https://x.com/jack", {
    attachments: [file("uskudar-evening.jpg", "image/jpeg", 1_812_007)] });
  add("deniz", 268, "The walk route, and the video: https://www.youtube.com/watch?v=dQw4w9WgXcQ", {
    attachments: [file("balat-walk-route.pdf", "application/pdf", 802_118)] });
  return messages;
}

export const MESSAGE_LAB_MESSAGES = lab();

/** Aiko's conversation with the local account, with the same kinds of text. */
export const MESSAGE_LAB_DM = {
  readThrough: 14,
  messages: [
    ["in", 60, "Formatting in a chat: **bold**, *italic*, __underline__, ~~strike~~ and ||a spoiler||"],
    ["out", 58, "Nice. And code: `npm run dev`\n```sh\ncargo check --workspace\n```"],
    ["in", 56, "> quoted line\nand my answer under it"],
    ["out", 54, "Here is the map https://images.example.com/kamakura-route.png"],
    ["in", 52, "yapinvite1:OPENkamakuratrip0001AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"],
    ["in", 50, "and a lot of others: yapjoin1:MEMBERtokyo0002BBBB yapinvite1:EXPIREDnightowls03CCCC"],
    ["out", 48, "Got it, thanks"],
    ["in", 46, "@Deniz did you see the timetable? https://timetable.example.com/shonan", null, null],
    ["out", 44, "Yes, checking it now", null, 7],
    ["in", 42, "You are quick! For the train: https://youtu.be/dQw4w9WgXcQ?t=42"],
    ["in", 40, "This is a reply to your first line", null, 1],
    ["out", 38, "A reply to something this device no longer has", null, "missing"],
    ["in", 36, "Last one, with a link to a page: www.example.com/kamakura"],
    ["out", 34, "\u{1f389}\u{1f389}\u{1f389}"],
  ],
};

/** `spaces` with Tokyo Crew's showcase channel added, or `null` when this world has none. */
export function withMessageLab(scenario, spaces) {
  if (scenario !== "message-body") return null;
  return spaces.map((space) =>
    space.key !== "tokyo"
      ? space
      : {
          ...space,
          channels: [...space.channels, MESSAGE_LAB_CHANNEL],
          messages: { ...space.messages, [MESSAGE_LAB_CHANNEL.key]: MESSAGE_LAB_MESSAGES },
        },
  );
}

/** Captions with a link over files, newest in Elif's conversation (Aiko's is locked in the preview). */
const CAPTION_LINK_DMS = [
  ["in", 3, "The ferry thread is on https://x.com/jack",
    [{ file: "uskudar-evening.jpg", type: "image/jpeg", bytes: 1_812_007, state: "available", failure: null }]],
  ["out", 2, "The walk route, and the video: https://www.youtube.com/watch?v=dQw4w9WgXcQ",
    [{ file: "balat-walk-route.pdf", type: "application/pdf", bytes: 802_118, state: "available", failure: null }]],
  // A video and a file in every download state: not fetched yet (Download starts them), and failed.
  ["in", 1, "The trailer and the photo archive", [
    { file: "trailer.mp4", type: "video/mp4", bytes: 23_383_244, state: "not_downloaded", failure: null },
    { file: "kadikoy-archive.zip", type: "application/zip", bytes: 18_403_221, state: "not_downloaded", failure: null },
  ]],
  ["in", 1, "And the ones that did not come through", [
    { file: "trailer-cut.mp4", type: "video/mp4", bytes: 23_383_244, state: "failed", failure: "dm_attachment_sender_unreachable" },
    { file: "kadikoy-notes.pdf", type: "application/pdf", bytes: 1_402_118, state: "failed", failure: "dm_attachment_sender_unreachable" },
  ]],
];

/**
 * The showcase conversation replaces Aiko's in the `message-body` world, and Elif's ends with
 * captions over files; the other friends keep theirs.
 */
export function withMessageLabDm(scenario, directMessages) {
  if (scenario !== "message-body") return directMessages;
  const elif = directMessages[accountId("elif")];
  return {
    ...directMessages,
    [accountId("aiko")]: structuredClone(MESSAGE_LAB_DM),
    ...(elif === undefined ? {} : {
      [accountId("elif")]: {
        ...elif,
        readThrough: elif.messages.length + CAPTION_LINK_DMS.length,
        messages: [...elif.messages, ...structuredClone(CAPTION_LINK_DMS)],
      },
    }),
  };
}
