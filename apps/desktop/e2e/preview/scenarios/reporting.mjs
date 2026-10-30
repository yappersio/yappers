import { spaceId } from "../ids.mjs";
export const REPORTING_SCENARIOS = [
  // Desktop Space Settings checks the house checkbox outside the report sheet.
  {
    id: "reporting-settings-checkbox",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}`,
    steps: [
      { kind: "click-target", selector: '[data-scope="space-header"] [aria-haspopup="menu"]' },
      { kind: "click", role: "menuitem", nameKey: "scopedSpaces.spaceSettings" },
      { kind: "click", role: "button", nameKey: "spaceAdmin.sectionTitles.roles" },
      { kind: "click", role: "button", nameKey: "scopedSpaces.createRole" },
      { kind: "wait-for", selector: '[data-scope="checkbox"]' },
      { kind: "scroll-target", selector: '[data-scope="checkbox"][data-part="root"]' },
      { kind: "wait", ms: 900 },
    ],
  },
  {
    id: "reporting-profile",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}`,
    steps: [
      { kind: "seed-reporting", view: "profile" },
      { kind: "wait-for", selector: "[data-person-profile]" },
      { kind: "wait", ms: 900 },
    ],
  },
  {
    id: "reporting-sheet",
    world: "default",
    route: "/home",
    steps: [
      { kind: "seed-reporting", view: "sheet" },
      { kind: "wait-for", selector: "[data-report-sheet]" },
      { kind: "wait", ms: 900 },
    ],
  },
  {
    id: "reporting-queue",
    world: "default",
    route: "/home",
    steps: [
      { kind: "seed-reporting", view: "queue" },
      { kind: "wait-for", selector: "[data-reports-queue] .report-row" },
      { kind: "wait", ms: 900 },
    ],
  },
  ...["review", "submitted"].map((view) => ({
    id: `reporting-${view}`,
    world: "default",
    route: "/home",
    steps: [
      { kind: "seed-reporting", view },
      { kind: "wait", ms: 900 },
    ],
  })),
];
