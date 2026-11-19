// Polls: the card in a Space text channel in its live, voted, ended and
// counts-only states, its voters list, and the create dialog opened from the
// composer's plus menu.

import { channelId, spaceId } from "../ids.mjs";

const routeFor = (channel) => `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", channel)}`;
const OPEN_ROUTE = routeFor("polls-open");
const VOTED_ROUTE = routeFor("polls-voted");
const ENDED_ROUTE = routeFor("polls-ended");
const COUNTS_ROUTE = routeFor("polls-counts");
const CARD = '.hub-scope-poll[data-part="card"]';

export const POLLS_SCENARIOS = [
  { id: "poll-card-open", world: "default", route: OPEN_ROUTE, steps: [
    { kind: "wait-for", selector: CARD },
  ] },
  { id: "poll-card-voted", world: "default", route: VOTED_ROUTE, steps: [
    { kind: "wait-for", selector: `${CARD} [data-part="option"][data-chosen]` },
  ] },
  { id: "poll-card-ended", world: "default", route: ENDED_ROUTE, steps: [
    { kind: "wait-for", selector: `${CARD}[data-state="ended"]` },
  ] },
  { id: "poll-card-counts-only", world: "default", route: COUNTS_ROUTE, steps: [
    { kind: "wait-for", selector: `${CARD}:not([data-show-voters])` },
  ] },
  { id: "poll-voters", world: "default", route: OPEN_ROUTE, steps: [
    { kind: "wait-for", selector: `${CARD} [data-part="voters-toggle"]` },
    { kind: "click-target", selector: `${CARD} [data-part="voters-toggle"]` },
    { kind: "wait-for", selector: `${CARD} [data-part="voters"]` },
  ] },
  { id: "poll-create-dialog", world: "default", route: OPEN_ROUTE, steps: [
    { kind: "wait-for", selector: '[data-scope="composer"] [data-part="leading"] button' },
    { kind: "click-target", selector: '[data-scope="composer"] [data-part="leading"] button' },
    { kind: "wait-for", selector: '[id$="-row-create-poll"], [data-mobile-menu-row="create-poll"]' },
    { kind: "click-target", selector: '[id$="-row-create-poll"], [data-mobile-menu-row="create-poll"]' },
    { kind: "wait-for", selector: '[data-scope="poll"][data-part="create"]' },
  ] },
];
