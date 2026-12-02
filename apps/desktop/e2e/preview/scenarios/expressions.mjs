// Test round 1, GIFs (D9): the picker's three tabs, the privacy dialog and a
// received GIF/sticker timeline. The `gifs` and `gifs-privacy` worlds carry
// local placeholder images, so no capture calls GIPHY.

import { accountId, channelId, spaceId } from "../ids.mjs";

const general = `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`;
const waitComposer = { kind: "wait-for", selector: 'form[data-scope="composer"] textarea' };
const openPicker = { kind: "click", role: "button", nameKey: "expressions.trigger" };
const waitPicker = { kind: "wait-for", selector: '[data-scope="expression-picker"]' };

export const EXPRESSIONS_SCENARIOS = [
  {
    id: "gifs-picker-gifs",
    world: "gifs",
    route: general,
    params: { run: "none" },
    steps: [
      waitComposer,
      openPicker,
      waitPicker,
      { kind: "click", role: "radio", nameKey: "expressions.tabs.gif" },
      { kind: "wait-for", selector: '[data-gif-tile]' },
    ],
  },
  {
    id: "gifs-picker-stickers",
    world: "gifs",
    route: general,
    params: { run: "none" },
    steps: [
      waitComposer,
      openPicker,
      waitPicker,
      { kind: "click", role: "radio", nameKey: "expressions.tabs.stickers" },
      { kind: "wait-for", selector: '[data-part="sticker"]' },
    ],
  },
  {
    id: "gifs-picker-emoji",
    world: "gifs",
    route: general,
    params: { run: "none" },
    steps: [waitComposer, openPicker, waitPicker],
  },
  {
    id: "gifs-sticker-manager",
    world: "gifs",
    route: general,
    params: { run: "none" },
    steps: [
      waitComposer,
      openPicker,
      waitPicker,
      { kind: "click", role: "radio", nameKey: "expressions.tabs.stickers" },
      { kind: "wait-for", selector: '[data-part="sticker"]' },
      { kind: "click", role: "button", nameKey: "expressions.sticker.manage" },
      { kind: "wait-for", selector: '[data-scope="dialog"][data-part="body"]' },
    ],
  },
  {
    id: "gifs-sticker-maker",
    world: "gifs",
    route: "/settings/stickers",
    params: { run: "none" },
    steps: [
      { kind: "wait-for", selector: "#settings-stickers-title" },
      { kind: "click", role: "button", nameKey: "expressions.maker.open" },
      { kind: "wait-for", selector: '[data-scope="dialog"][data-part="body"]' },
    ],
  },
  {
    id: "gifs-sticker-maker-filled",
    world: "gifs",
    route: "/settings/stickers",
    params: { run: "none" },
    steps: [
      { kind: "wait-for", selector: "#settings-stickers-title" },
      { kind: "click", role: "button", nameKey: "expressions.maker.open" },
      { kind: "wait-for", selector: '[data-scope="dialog"][data-part="body"]' },
      {
        kind: "files",
        selector: '[data-scope="dialog"] input[type="file"]',
        files: [
          "src/assets/stickers/yappers-mascot/cool.webp",
          "src/assets/stickers/yappers-mascot/dancing.webp",
          "src/assets/stickers/fluent-reactions/clap.webp",
        ],
      },
      { kind: "wait-for", selector: ".hub-sticker-maker-row" },
      { kind: "wait", ms: 400 },
    ],
  },
  {
    id: "gifs-sticker-import-file",
    world: "gifs",
    route: "/settings/stickers",
    params: { run: "none" },
    steps: [
      { kind: "wait-for", selector: "#settings-stickers-title" },
      { kind: "click", role: "button", nameKey: "expressions.importFile.open" },
      { kind: "wait-for", selector: '[data-scope="dialog"][data-part="body"]' },
    ],
  },
  {
    id: "gifs-sticker-import-file-preview",
    world: "gifs",
    route: "/settings/stickers",
    params: { run: "none" },
    steps: [
      { kind: "wait-for", selector: "#settings-stickers-title" },
      { kind: "click", role: "button", nameKey: "expressions.importFile.open" },
      { kind: "wait-for", selector: '[data-scope="dialog"][data-part="body"]' },
      {
        kind: "files",
        selector: '[data-scope="dialog"] input[type="file"]',
        files: ["src/assets/stickers/yappers-mascot/hi.webp"],
      },
      { kind: "wait-for", selector: ".hub-sticker-import-question" },
      { kind: "wait", ms: 400 },
    ],
  },
  {
    id: "gifs-picker-privacy",
    world: "gifs-privacy",
    route: general,
    params: { run: "none" },
    steps: [
      waitComposer,
      openPicker,
      waitPicker,
      { kind: "click", role: "radio", nameKey: "expressions.tabs.gif" },
      { kind: "wait-for", selector: '[data-scope="dialog"][data-part="body"]' },
    ],
  },
  {
    id: "gifs-received",
    world: "gifs",
    route: general,
  },
  // Review M4: a received DM sticker, its row at the end of Kenji's DM.
  {
    id: "gifs-dm-sticker",
    world: "gifs",
    route: `/messages/classic/${accountId("kenji")}`,
    steps: [{ kind: "wait-for", selector: '[data-scope="sticker-message"]' }],
  },
  {
    id: "gifs-received-privacy",
    world: "gifs-privacy",
    route: general,
  },
  {
    id: "gifs-settings-expressions",
    world: "gifs",
    route: `/spaces/${spaceId("tokyo")}`,
    params: { run: "none" },
    steps: [
      { kind: "click-target", selector: '[data-scope="space-nav"] button[aria-haspopup="menu"]' },
      { kind: "wait-for", selector: '[role="menu"]' },
      { kind: "click", role: "menuitem", nameKey: "scopedSpaces.spaceSettings" },
      { kind: "wait-for", selector: '[data-space-settings]' },
      { kind: "click-target", selector: '[data-section="expressions"]' },
      { kind: "wait-for", selector: '[data-part="expressions"]' },
    ],
  },
  {
    id: "gifs-settings-expressions-phone",
    world: "gifs",
    route: `/spaces/${spaceId("tokyo")}`,
    params: { run: "none" },
    steps: [
      { kind: "click-target", selector: '[data-mobile-action="left"]' },
      { kind: "wait-for", selector: '[data-scope="space-nav"] button[aria-haspopup="menu"]' },
      { kind: "click-target", selector: '[data-scope="space-nav"] button[aria-haspopup="menu"]' },
      { kind: "wait-for", selector: '[role="menu"]' },
      { kind: "click", role: "menuitem", nameKey: "scopedSpaces.spaceSettings" },
      { kind: "wait-for", selector: '[data-space-settings]' },
      { kind: "click", role: "button", nameKey: "spaceAdmin.sectionTitles.expressions" },
      { kind: "wait-for", selector: '[data-part="expressions"]' },
    ],
  },
];
