// P6's scenario catalogue (hub-rebuild-plan.md 6.3). P0's first version,
// built against today's Messages UI (`features/messages/*`); P6 extends
// this to the full list (Canvas layouts, delivery states, appearance, and
// so on) once it rebuilds these screens.

import { accountId } from "../ids.mjs";

export const MESSAGES_SCENARIOS = [
  { id: "messages-chooser", world: "default", route: "/messages" },
  { id: "messages-no-friends", world: "empty", route: "/messages" },
  {
    id: "messages-classic",
    world: "default",
    route: `/messages/classic/${accountId("aiko")}`,
  },
  {
    id: "messages-classic-loading",
    world: "loading",
    route: `/messages/classic/${accountId("aiko")}`,
  },
];
