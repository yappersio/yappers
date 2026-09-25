// P4's scenario catalogue (hub-rebuild-plan.md 6.3). P0's first version,
// built against today's Spaces admin screens (`features/scopedSpaces/*`);
// P4 extends this to the full list (roles, categories, join requests,
// channel access, and so on) once it rebuilds these screens.

import { spaceId } from "../ids.mjs";

export const SPACES_ADMIN_SCENARIOS = [
  { id: "spaces-members", world: "default", route: `/spaces/${spaceId("tokyo")}` },
  {
    id: "spaces-members-500",
    world: "default",
    crowd: true,
    route: `/spaces/${spaceId("crowd-large-space")}`,
  },
  { id: "spaces-space-settings", world: "default", route: `/spaces/${spaceId("tokyo")}` },
];
