import { describe, expect, it } from "vitest";

import {
  backedRouteKind,
  backedRoutePath,
  backedRouteTargets,
  backedUtilityTargets,
} from "./backedTargetRegistry";

describe("backed target registry", () => {
  it("registers only exited product routes and utilities", () => {
    expect(backedRouteTargets.map((target) => target.kind)).toEqual([
      "home",
      "people",
      "messages",
      "workspaces",
      "spaces",
      "devices",
      "activity",
      "settings",
    ]);
    expect(backedUtilityTargets.map((target) => target.kind)).toEqual([
      "network-activity",
    ]);
    expect(JSON.stringify(backedRouteTargets)).not.toMatch(/files|apps/i);
    expect(JSON.stringify(backedUtilityTargets)).not.toMatch(
      /spaces|files|apps|messages/i,
    );
  });

  it("round trips registered routes only", () => {
    expect(backedRouteKind(backedRoutePath("home"))).toBe("home");
    expect(backedRouteKind(backedRoutePath("people"))).toBe("people");
    expect(backedRouteKind(backedRoutePath("messages"))).toBe("messages");
    expect(backedRouteKind("/messages/peer")).toBe("messages");
    expect(backedRouteKind(backedRoutePath("spaces"))).toBe("spaces");
    expect(backedRouteKind("/spaces/space/channels/general")).toBe("spaces");
    expect(backedRouteKind(backedRoutePath("devices"))).toBe("devices");
    expect(backedRouteKind(backedRoutePath("activity"))).toBe("activity");
    expect(backedRouteKind(backedRoutePath("settings"))).toBe("settings");
    expect(backedRouteKind("/settings/profile")).toBe("settings");
    expect(backedRouteKind("/files")).toBeNull();
  });
});
