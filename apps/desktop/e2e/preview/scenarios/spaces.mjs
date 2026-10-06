// P3's scenario catalogue (hub-rebuild-plan.md 6.3). P0's first version,
// built against today's Spaces UI (`features/scopedSpaces/*`); P3 extends
// this to the full list (search, attachments, edit and delete, the pending
// divider, and so on) once it rebuilds these screens.

import { channelId, spaceId } from "../ids.mjs";

export const SPACES_SCENARIOS = [
  { id: "spaces-none", world: "empty", route: "/spaces" },
  { id: "spaces-pick", world: "default", route: "/spaces" },
  {
    id: "spaces-select-channel",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}`,
  },
  {
    id: "spaces-text",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
  },
  {
    id: "spaces-text-long",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
  },
  {
    id: "spaces-text-loading",
    world: "loading",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
  },
  {
    id: "spaces-text-several-typing",
    world: "space-several-typing",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
  },
  {
    id: "spaces-text-error",
    world: "error",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
  },
  { id: "spaces-create-space", world: "default", route: "/spaces" },
  {
    id: "spaces-no-channels",
    world: "new-space",
    route: `/spaces/${spaceId("sunday-hikes")}`,
  },
];
