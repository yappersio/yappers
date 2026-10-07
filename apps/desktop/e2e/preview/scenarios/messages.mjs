// P6's scenario catalogue (hub-rebuild-plan.md 6.3): direct messages and
// Canvases (design-system 10.9). Steps address controls by role and catalog
// key, so they run in either locale.
//
// Not expressible with today's step kinds, and covered by P6's own browser
// script instead (the rebuild log names it): a Canvas with panels (creating
// one needs a typed name), the Blur slider and a background image (a file
// has to be picked), a drag between panels, and the delivery ticks after a
// send (the preview's direct-message mock answers a send with a delivery id
// its history never shows, so no own message carries a tick in the preview).

import { accountId } from "../ids.mjs";

const aiko = `/messages/classic/${accountId("aiko")}`;

export const MESSAGES_SCENARIOS = [
  { id: "messages-chooser", world: "default", route: "/messages" },
  { id: "messages-no-friends", world: "empty", route: "/messages" },
  { id: "messages-classic", world: "default", route: aiko },
  { id: "messages-classic-loading", world: "loading", route: aiko },
  { id: "messages-classic-offline", world: "offline", route: aiko },
  { id: "messages-classic-update-required", world: "dm-update-required", route: aiko },
  // P-MULTI-DEVICE-DM, D4: the (edited) marker, an own DM edited in place, and the delete question.
  { id: "messages-classic-edited", world: "dm-edited", route: aiko },
  {
    id: "messages-classic-edit-in-place",
    world: "dm-edited",
    route: aiko,
    steps: [
      { kind: "click", role: "button", nameKey: "messages.editMessage" },
      { kind: "wait", ms: 400 },
    ],
  },
  {
    id: "messages-classic-delete-dialog",
    world: "dm-edited",
    route: aiko,
    steps: [
      { kind: "click", role: "button", nameKey: "messages.deleteMessage" },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "messages-appearance",
    world: "default",
    route: aiko,
    steps: [
      { kind: "click", role: "button", nameKey: "messages.appearanceOpenClassic" },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "messages-clear-dialog",
    world: "default",
    route: aiko,
    steps: [
      { kind: "click", role: "button", nameKey: "messages.clearThisDeviceEllipsis" },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "messages-block-dialog",
    world: "default",
    route: aiko,
    steps: [
      { kind: "click", role: "button", nameKey: "messages.blockEllipsis" },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "messages-new-canvas",
    world: "default",
    route: "/messages",
    steps: [
      { kind: "click", role: "button", nameKey: "messages.createCanvas" },
      { kind: "wait", ms: 600 },
    ],
  },
];
