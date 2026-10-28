import { spaceId } from "../ids.mjs";
export const REPORTING_SCENARIOS = [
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
];
