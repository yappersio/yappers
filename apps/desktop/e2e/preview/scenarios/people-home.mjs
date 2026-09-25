// P7's scenario catalogue (hub-rebuild-plan.md 6.3). P0's first version,
// built against today's Home and People UI (`features/home/*`,
// `features/people/*`); P7 extends this to the full list (attention states,
// the QR code, block confirmation, and so on) once it rebuilds these
// screens.

export const PEOPLE_HOME_SCENARIOS = [
  { id: "home", world: "default", route: "/home" },
  { id: "home-no-profile", world: "empty", route: "/home" },
  { id: "people-friends", world: "default", route: "/people" },
  { id: "people-empty", world: "empty", route: "/people" },
];
