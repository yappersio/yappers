// P7's scenario catalogue (hub-rebuild-plan.md 6.3). P0's first version,
// built against today's Home and People UI (`features/home/*`,
// `features/people/*`); P7 extends this to the full list (attention states,
// the QR code, block confirmation, and so on) once it rebuilds these
// screens.

import { accountId } from "../ids.mjs";

export const PEOPLE_HOME_SCENARIOS = [
  { id: "mobile-blocked", world: "default", route: "/people/blocked" },
  { id: "mobile-people-search", world: "default", route: "/people", steps: [
    { kind: "click", role: "button", nameKey: "people.search" },
    { kind: "wait-for", selector: '.mobile-tab-search input' },
  ] },
  { id: "home", world: "default", route: "/home" },
  {
    id: "first-space-welcome",
    world: "empty",
    route: "/home",
    steps: [
      { kind: "navigate", route: "/home" },
      { kind: "wait-for", selector: "[data-first-space]" },
      { kind: "wait", ms: 500 },
    ],
  },
  {
    id: "first-space-template",
    world: "empty",
    route: "/home",
    steps: [
      { kind: "navigate", route: "/home" },
      { kind: "wait-for", selector: '[data-first-space] [data-template="gaming"]' },
      { kind: "click-target", selector: '[data-first-space] [data-template="gaming"]' },
      { kind: "wait", ms: 500 },
    ],
  },
  {
    id: "first-space-pulses",
    world: "empty",
    route: "/home",
    steps: [
      { kind: "navigate", route: "/home" },
      { kind: "wait-for", selector: "[data-first-space]" },
      { kind: "click-target", selector: '[data-scope="dialog"][data-part="close"]' },
      { kind: "wait", ms: 500 },
    ],
  },
  {
    id: "first-space-hint-spaces",
    world: "empty",
    route: "/home",
    steps: [
      { kind: "navigate", route: "/home" },
      { kind: "wait-for", selector: "[data-first-space]" },
      { kind: "click-target", selector: '[data-scope="dialog"][data-part="close"]' },
      { kind: "wait", ms: 400 },
      { kind: "hover-target", selector: '[data-first-run-hint="spaces"]' },
      { kind: "wait", ms: 900 },
    ],
  },
  {
    id: "first-space-hint-friends",
    world: "empty",
    route: "/home",
    steps: [
      { kind: "navigate", route: "/home" },
      { kind: "wait-for", selector: "[data-first-space]" },
      { kind: "click-target", selector: '[data-scope="dialog"][data-part="close"]' },
      { kind: "wait", ms: 400 },
      { kind: "hover-target", selector: '[data-first-run-hint="friends"]' },
      { kind: "wait", ms: 900 },
    ],
  },
  {
    id: "home-download",
    world: "default",
    route: "/home",
    steps: [
      { kind: "seed-inbox", variant: "download" },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "home-download-hover",
    world: "default",
    route: "/home",
    steps: [
      { kind: "seed-inbox", variant: "download" },
      { kind: "wait", ms: 300 },
      { kind: "hover-target", selector: '[data-scope="home-recent"][data-part="row"][data-kind="downloadComplete"]' },
      { kind: "wait", ms: 900 },
    ],
  },
  {
    id: "home-download-mobile",
    world: "default",
    route: "/home",
    steps: [
      { kind: "seed-inbox", variant: "download" },
      { kind: "navigate", route: "/home" },
      { kind: "wait", ms: 600 },
    ],
  },
  { id: "home-no-profile", world: "empty", route: "/home" },
  { id: "people-friends", world: "default", route: "/people" },
  {
    id: "friend-profile-safety-words",
    world: "default",
    route: "/people",
    params: { profile: accountId("aiko") },
    steps: [
      { kind: "wait-for", selector: "[data-person-profile]" },
      { kind: "click-target", selector: "[data-friend-safety-verify]" },
      { kind: "wait-for", selector: "[data-scope=friend-safety][data-part=words]" },
      { kind: "wait", ms: 600 },
    ],
  },
  {
    id: "people-deep-link-short-code",
    world: "default",
    route: "/people",
    steps: [
      { kind: "open-intent", url: "yappers://people/add?invite=4XH2K-9MQ7R" },
      { kind: "wait-for", selector: "[data-people-origin]" },
      { kind: "wait", ms: 900 },
    ],
  },
  { id: "people-empty", world: "empty", route: "/people" },
  // Owner 2026-10-24: Sam's incoming request, with what the reader's records say of the account.
  {
    id: "identity-friend-request",
    world: "default",
    route: "/people",
    steps: [
      { kind: "click", role: "button", nameKey: "people.pending" },
      { kind: "click-named", role: "listitem", name: "Sam Carter", scope: "person-row" },
      { kind: "wait", ms: 900 },
    ],
  },
  // A request from a newer account under a friend's exact name.
  {
    id: "identity-friend-impostor",
    world: "default",
    route: "/people",
    steps: [
      { kind: "click", role: "button", nameKey: "people.pending" },
      { kind: "click-named", role: "listitem", name: "Aiko Tanaka", scope: "person-row" },
      { kind: "wait", ms: 900 },
    ],
  },
  {
    id: "identity-friend-impostor-phone",
    world: "default",
    route: "/people",
    steps: [
      { kind: "click", role: "button", nameKey: "people.pending" },
      { kind: "wait", ms: 500 },
      { kind: "click-named", role: "button", name: "Aiko Tanaka" },
      { kind: "wait", ms: 900 },
    ],
  },
  {
    id: "identity-friend-list-phone",
    world: "default",
    route: "/people",
    steps: [
      { kind: "click", role: "button", nameKey: "people.pending" },
      { kind: "wait", ms: 900 },
    ],
  },
  {
    id: "identity-friend-request-phone",
    world: "default",
    route: "/people",
    steps: [
      { kind: "click", role: "button", nameKey: "people.pending" },
      { kind: "wait", ms: 500 },
      { kind: "click-named", role: "button", name: "Sam Carter" },
      { kind: "wait", ms: 900 },
    ],
  },
];
