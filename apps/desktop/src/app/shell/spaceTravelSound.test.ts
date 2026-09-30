import { describe, expect, it } from "vitest";

import { spaceTravelSound } from "./spaceTravelSound";

const SPACES = [{ spaceId: "tokyo" }, { spaceId: "istanbul" }, { spaceId: "hub-dev" }];

describe("which way a Space travel sounds", () => {
  it("goes forward to a Space further down the list, and back to one further up", () => {
    expect(spaceTravelSound(SPACES, "tokyo", "istanbul")).toBe("travelForward");
    expect(spaceTravelSound(SPACES, "tokyo", "hub-dev")).toBe("travelForward");
    expect(spaceTravelSound(SPACES, "hub-dev", "istanbul")).toBe("travelBack");
    expect(spaceTravelSound(SPACES, "istanbul", "tokyo")).toBe("travelBack");
  });

  it("goes forward from somewhere that is no Space: Home, a chat, Settings", () => {
    expect(spaceTravelSound(SPACES, null, "hub-dev")).toBe("travelForward");
    expect(spaceTravelSound(SPACES, null, "tokyo")).toBe("travelForward");
  });

  it("goes forward when either Space is not in the list", () => {
    expect(spaceTravelSound(SPACES, "gone", "tokyo")).toBe("travelForward");
    expect(spaceTravelSound(SPACES, "hub-dev", "not-listed")).toBe("travelForward");
    expect(spaceTravelSound([], "tokyo", "istanbul")).toBe("travelForward");
  });

  it("goes forward for the Space already on screen", () => {
    expect(spaceTravelSound(SPACES, "istanbul", "istanbul")).toBe("travelForward");
  });
});
