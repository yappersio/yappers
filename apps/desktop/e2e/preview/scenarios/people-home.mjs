// P7's scenario catalogue (hub-rebuild-plan.md 6.3). P0's first version,
// built against today's Home and People UI (`features/home/*`,
// `features/people/*`); P7 extends this to the full list (attention states,
// the QR code, block confirmation, and so on) once it rebuilds these
// screens.

import { accountId } from "../ids.mjs";

/** A fixed, valid `yappers-template:` link for the Book club preview (no host is contacted). */
const BOOK_CLUB_TEMPLATE_LINK =
  "yappers-template:eyJmb3JtYXQiOiJ5YXBwZXJzLXNwYWNlLXRlbXBsYXRlIiwidmVyc2lvbiI6MSwibmFtZSI6IkJvb2sgY2x1YiIsImRlc2NyaXB0aW9uIjoiQSBxdWlldCBwbGFjZSBmb3IgdGhlIG1vbnRobHkgcmVhZC4iLCJsb2NhbGUiOiJlbiIsImFjY2VudCI6IiM0ZjdjZmYiLCJjYXRlZ29yaWVzIjpbIkluZm8iLCJSZWFkaW5nIl0sImNoYW5uZWxzIjpbeyJuYW1lIjoid2VsY29tZSIsImtpbmQiOiJ0ZXh0IiwiY2F0ZWdvcnkiOiJJbmZvIiwicmVhZF9vbmx5X2ZvciI6WyJAZXZlcnlvbmUiXSwidG9waWMiOiJTdGFydCBoZXJlLiJ9LHsibmFtZSI6ImdlbmVyYWwiLCJraW5kIjoidGV4dCIsImNhdGVnb3J5IjoiSW5mbyJ9LHsibmFtZSI6InNwb2lsZXJzIiwia2luZCI6ImZvcnVtIiwiY2F0ZWdvcnkiOiJSZWFkaW5nIiwic2xvd19tb2RlIjo2MCwiZm9ydW1fdGFncyI6WyJUaGVvcnkiLCJGaW5pc2hlZCJdfV0sInJvbGVzIjpbeyJuYW1lIjoiSG9zdCIsImNvbG9yIjoiI2M5YTIyNyIsInBlcm1pc3Npb25zIjpbIm1hbmFnZV9zcGFjZSIsInNlbmRfbWVzc2FnZSIsInZpZXdfY2hhbm5lbCJdLCJob2lzdCI6dHJ1ZX1dLCJhdXRvbW9kIjp7ImxpbmtfbW9kZSI6ImFsbG93IiwibGlua19hY3Rpb24iOiJob2xkIiwibGlua19leGVtcHRfcm9sZSI6Ikhvc3QiLCJsaW5rX2RvbWFpbnMiOlsiZXhhbXBsZS5jb20iXSwibWVudGlvbl9saW1pdCI6OCwibWVudGlvbl9hY3Rpb24iOiJob2xkIiwicmVwZWF0X2NvdW50Ijo0LCJyZXBlYXRfd2luZG93X3NlY29uZHMiOjIwLCJyYXRlX2NvdW50IjoyMCwiZXhlbXB0X3JvbGVzIjpbIkhvc3QiXX0sImpvaW5fZ3VhcmQiOnsibG9ja2Rvd24iOmZhbHNlLCJtYXhfam9pbnMiOjIwLCJwZXJfbWludXRlcyI6MTB9LCJ3ZWxjb21lIjoiV2VsY29tZSEgU2F5IGhlbGxvIGluICNnZW5lcmFsLiIsInN1Z2dlc3RlZF9ib3RzIjpbeyJuYW1lIjoiRWNobyIsInNvdXJjZSI6ImdpdGh1Yjp5YXBwZXJzaW8veWFwcGVycy9ib3RzL2V4YW1wbGVzL2VjaG8iLCJ3aHkiOiJSZXBlYXRzIGEgbGluZSBmb3IgdGVzdGluZy4ifSx7Im5hbWUiOiJXZWxjb21lIGNyZXciLCJzb3VyY2UiOiJodHRwczovL2V4YW1wbGUuY29tL3dlbGNvbWUtYm90Lmpzb24iLCJ3aHkiOiJHcmVldHMgZWFjaCBuZXcgbWVtYmVyLiJ9XX0";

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
    id: "first-space-template-community",
    world: "empty",
    route: "/home",
    steps: [
      { kind: "navigate", route: "/home" },
      { kind: "wait-for", selector: '[data-first-space] [data-template="community"]' },
      { kind: "click-target", selector: '[data-first-space] [data-template="community"]' },
      { kind: "wait", ms: 500 },
    ],
  },
  {
    id: "first-space-template-language",
    world: "empty",
    route: "/home",
    steps: [
      { kind: "navigate", route: "/home" },
      { kind: "wait-for", selector: '[data-first-space] [data-template="gaming"]' },
      { kind: "click-target", selector: '[data-first-space] [data-template="gaming"]' },
      { kind: "wait-for", selector: '[data-first-space] [data-part="template-language"] [role="combobox"]' },
      { kind: "click-target", selector: '[data-first-space] [data-part="template-language"] [role="combobox"]' },
      { kind: "wait-for", selector: '[data-scope="select"] [role="listbox"]' },
      { kind: "wait", ms: 400 },
    ],
  },
  {
    id: "first-space-import",
    world: "empty",
    route: "/home",
    steps: [
      { kind: "navigate", route: "/home" },
      { kind: "wait-for", selector: "[data-first-space]" },
      { kind: "click-target", selector: '[data-first-space] [data-kind="import-template"]' },
      { kind: "wait-for", selector: '[data-scope="space-template"][data-part="import"]' },
      { kind: "wait", ms: 300 },
    ],
  },
  {
    id: "first-space-import-preview",
    world: "empty",
    route: "/home",
    steps: [
      { kind: "navigate", route: "/home" },
      { kind: "wait-for", selector: "[data-first-space]" },
      { kind: "click-target", selector: '[data-first-space] [data-kind="import-template"]' },
      { kind: "wait-for", selector: '[data-scope="space-template"] textarea' },
      { kind: "fill", selector: '[data-scope="space-template"] textarea', value: BOOK_CLUB_TEMPLATE_LINK },
      { kind: "click", role: "button", nameKey: "spaceTemplates.preview" },
      { kind: "wait-for", selector: '[data-scope="space-template"][data-part="preview"]' },
      { kind: "wait", ms: 400 },
    ],
  },
  {
    id: "first-space-import-name",
    world: "empty",
    route: "/home",
    steps: [
      { kind: "navigate", route: "/home" },
      { kind: "wait-for", selector: "[data-first-space]" },
      { kind: "click-target", selector: '[data-first-space] [data-kind="import-template"]' },
      { kind: "wait-for", selector: '[data-scope="space-template"] textarea' },
      { kind: "fill", selector: '[data-scope="space-template"] textarea', value: BOOK_CLUB_TEMPLATE_LINK },
      { kind: "click", role: "button", nameKey: "spaceTemplates.preview" },
      { kind: "wait-for", selector: '[data-scope="space-template"][data-part="preview"]' },
      { kind: "click", role: "button", nameKey: "spaceTemplates.continueLabel" },
      { kind: "wait-for", selector: '[data-scope="space-template"][data-part="name"]' },
      { kind: "wait", ms: 300 },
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
  // Decision 2026-10-24: Sam's incoming request, with what the reader's records say of the account.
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
  // The friend code's QR dialog (typography pass, 2026-12-04): the yapp.contact link as one
  // middle-truncated field with its copy button inline, under the QR.
  {
    id: "friend-code-qr",
    world: "default",
    route: "/people",
    steps: [
      { kind: "click", role: "button", nameKey: "shortCodes.showQr" },
      { kind: "wait-for", selector: '[data-scope="short-code"][data-part="qr-dialog"]' },
      { kind: "wait", ms: 600 },
    ],
  },
];
