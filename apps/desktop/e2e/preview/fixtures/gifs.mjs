// The `gifs` world (test round 1, GIFs, D9): Tokyo Crew's #general gains one
// received GIF, one sticker and one unavailable GIF, so the timeline shows
// GifCard's normal, sticker and invalid states. The images themselves are the
// preview's own local placeholders (giphyPreview.ts); no GIPHY host is called.

const GIF = {
  id: "preview1",
  title: "A waving crab",
  animatedUrl: "https://media.giphy.com/media/preview1/giphy.gif",
  stillUrl: "https://media.giphy.com/media/preview1/giphy.png",
  width: 160,
  height: 120,
};

const STICKER = {
  title: "Smiley",
  width: 96,
  height: 96,
  stickerId: "b".repeat(64),
  packItem: null,
};

/** Adds the expression messages to Tokyo Crew's `#general` for `gifs`. */
export function withGifs(scenario, specs) {
  if (scenario !== "gifs" && scenario !== "gifs-privacy") return null;
  const spaces = structuredClone(specs);
  const tokyo = spaces.find((space) => space.key === "tokyo");
  if (tokyo === undefined) return spaces;
  const general = tokyo.messages?.general ?? [];
  general.push(
    ["aiko", 4, null, { gif: GIF }],
    [
      "kenji",
      3,
      null,
      {
        sticker: STICKER,
        attachments: [
          { file: "sticker.webp", type: "image/webp", bytes: 12_288, state: "available" },
        ],
      },
    ],
    ["sofia", 2, null, { gif: { ...GIF, id: "broken" }, gifInvalid: true }],
  );
  tokyo.messages = { ...tokyo.messages, general };
  return spaces;
}
