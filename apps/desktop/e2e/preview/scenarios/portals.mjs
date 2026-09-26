// P2A's portal-frame catalogue (hub-rebuild-plan.md 6.3): `portal-space`,
// `portal-quick`, `portal-peer`, `switch-accent` and `handoff` at named
// freeze fractions. P2A fills the rest in when it builds the real
// transitions; `portal-quick` below is P0's own (batch A round, item 6),
// authorised as a one-scenario exception to this file's usual ownership.

import { channelId, spaceId } from "../ids.mjs";

export const PORTALS_SCENARIOS = [
  {
    // The quick-portal freeze recipe: `portalStore.ts`'s `choosePortalVariant`
    // only ever lands "quick" deterministically for `kind: "space-quick"`,
    // which `spaceTravel.ts` builds only from a travel request carrying
    // `quick: true` -- itself only reachable through `ShellFrame.tsx`'s
    // Ctrl+1..9 / Ctrl+Alt+Up/Down shortcuts, never a plain switcher click
    // (that resolves "quick" only inside the narrow, timing-dependent
    // RAPID_TRAVEL_MS window, portalStore.ts). So this arms the freeze for
    // "space-quick" specifically, then presses Ctrl+2 to jump straight to
    // this world's second Space -- confirmed live (a throwaway probe, not
    // committed) to land a `variant: "quick"` entry in `__HUB_PORTAL__.log`
    // at exactly the requested fraction.
    id: "portal-quick",
    world: "default",
    route: `/spaces/${spaceId("tokyo")}/channels/${channelId("tokyo", "general")}`,
    steps: [{ kind: "portal-freeze", portalKind: "space-quick", p: 0.5 }, { kind: "key", key: "2", ctrl: true }],
  },
];
