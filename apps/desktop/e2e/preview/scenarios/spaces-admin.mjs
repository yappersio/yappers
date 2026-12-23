// P4's scenario catalogue (hub-rebuild-plan.md 6.3). P0's first version,
// built against today's Spaces admin screens (`features/scopedSpaces/*`);
// P4 extends this to the full list (roles, categories, join requests,
// channel access, and so on) once it rebuilds these screens.

import { channelId, spaceId } from "../ids.mjs";

const tokyo = `/spaces/${spaceId("tokyo")}`;

export const SPACES_ADMIN_SCENARIOS = [
  { id: "spaces-members", world: "default", route: `/spaces/${spaceId("tokyo")}` },
  {
    id: "spaces-members-500",
    world: "default",
    crowd: true,
    route: `/spaces/${spaceId("crowd-large-space")}`,
  },
  {
    id: "spaces-members-500-timeline",
    world: "default",
    crowd: true,
    route: `/spaces/${spaceId("crowd-large-space")}/channels/${channelId("crowd-large-space", "general")}`,
  },
  { id: "spaces-space-settings", world: "default", route: `/spaces/${spaceId("tokyo")}` },
  // R7-4: a member's view of Film Club's relays, with the trust switch; in privacy mode with
  // its hint, and outside it without.
  {
    id: "space-relays-trust",
    world: "space-relays-privacy",
    route: `/spaces/${spaceId("film-club")}`,
    steps: [
      { kind: "click", role: "button", nameKey: "scopedSpaces.relays.title" },
      { kind: "wait", ms: 700 },
    ],
  },
  // ADR 0063: the owner's waiting offer in Space settings, and the heir's notice on the Space.
  {
    id: "ownership-offer-owner",
    world: "ownership-offer-owner",
    route: `/spaces/${spaceId("istanbul")}`,
    steps: [
      { kind: "click-target", selector: '[data-scope="space-nav"] [data-part="actions"] button[aria-haspopup="menu"]' },
      { kind: "wait", ms: 300 },
      { kind: "click", role: "menuitem", nameKey: "scopedSpaces.spaceSettings" },
      { kind: "wait", ms: 700 },
      { kind: "click-target", selector: '[data-space-settings] [data-section="members"]' },
      { kind: "wait", ms: 700 },
      { kind: "scroll-target", selector: '[data-part="offer"]' },
      { kind: "wait", ms: 500 },
    ],
  },
  {
    id: "ownership-offer-heir",
    world: "ownership-offer-heir",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [{ kind: "wait", ms: 700 }],
  },
  {
    id: "ownership-offer-heir-inbox",
    world: "ownership-offer-heir",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [
      { kind: "click-target", selector: "[data-inbox-bell]" },
      { kind: "wait", ms: 700 },
    ],
  },
  {
    id: "ownership-accepted",
    world: "ownership-accepted",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [{ kind: "wait", ms: 700 }],
  },
  {
    id: "ownership-declined",
    world: "ownership-declined",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [{ kind: "wait", ms: 700 }],
  },
  {
    id: "space-relays-trust-changed",
    world: "space-relays-changed",
    route: `/spaces/${spaceId("film-club")}`,
    steps: [
      { kind: "click", role: "button", nameKey: "scopedSpaces.relays.title" },
      { kind: "wait", ms: 700 },
    ],
  },
  {
    id: "space-relays-trust-standard",
    world: "default",
    route: `/spaces/${spaceId("film-club")}`,
    steps: [
      { kind: "click", role: "button", nameKey: "scopedSpaces.relays.title" },
      { kind: "wait", ms: 700 },
    ],
  },
  // Decision 2026-10-24: who an account is where the reader decides about it (`AccountIdentity`).
  {
    id: "identity-join-requests",
    world: "default",
    route: tokyo,
    steps: [
      { kind: "click", role: "button", nameKey: "scopedSpaces.joinRequestsReview" },
      { kind: "wait", ms: 900 },
    ],
  },
  {
    id: "identity-join-requests-refused",
    world: "default",
    route: tokyo,
    params: { joinRefused: "3", joinRefusedAt: "1784893700000" },
    steps: [
      { kind: "click", role: "button", nameKey: "scopedSpaces.joinRequestsReview" },
      { kind: "wait", ms: 900 },
    ],
  },
  {
    id: "identity-join-requests-refused-mobile",
    world: "default",
    route: tokyo,
    params: { joinRefused: "3", joinRefusedAt: "1784893700000" },
    steps: [
      { kind: "click", role: "button", nameKey: "scopedSpaces.members" },
      { kind: "wait", ms: 700 },
      { kind: "click", role: "button", nameKey: "scopedSpaces.joinRequestsReview" },
      { kind: "wait", ms: 900 },
    ],
  },
  {
    id: "identity-member-card",
    world: "default",
    route: tokyo,
    steps: [
      { kind: "click-named", role: "listitem", name: "Kenji Sato", scope: "space-members" },
      { kind: "wait", ms: 900 },
    ],
  },
  {
    id: "identity-member-card-phone",
    world: "default",
    route: tokyo,
    steps: [
      { kind: "click", role: "button", nameKey: "scopedSpaces.members" },
      { kind: "wait", ms: 700 },
      { kind: "click-named", role: "button", name: "Kenji Sato" },
      { kind: "wait", ms: 900 },
    ],
  },
  {
    id: "identity-bans-phone",
    world: "default",
    route: tokyo,
    steps: [
      { kind: "click", role: "button", nameKey: "scopedSpaces.members" },
      { kind: "wait", ms: 700 },
      { kind: "scroll", role: "heading", nameKey: "scopedSpaces.bannedHeading" },
      { kind: "wait", ms: 600 },
    ],
  },
  // Film Club's #reviews: a member under a friend's exact name, marked in the timeline and the list.
  {
    id: "identity-timeline-impostor",
    world: "default",
    route: `/spaces/${spaceId("film-club")}/channels/${channelId("film-club", "reviews")}`,
    steps: [{ kind: "wait", ms: 900 }],
  },
  {
    id: "identity-bans",
    world: "default",
    route: tokyo,
    steps: [
      { kind: "scroll", role: "heading", nameKey: "scopedSpaces.bannedHeading" },
      { kind: "wait", ms: 600 },
    ],
  },
];
