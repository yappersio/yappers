import { describe, expect, it } from "vitest";
import { truncateOrbitLabel } from "./orbitLabels";

describe("orbit label text", () => {
  it("keeps a short name whole and caps a long one at eighteen characters", () => {
    expect(truncateOrbitLabel("Ada")).toBe("Ada");
    expect(truncateOrbitLabel("Space mirror: Tokyo Crew")).toBe("Space mirror: Tok…");
    expect([...truncateOrbitLabel("Bir çok uzun cihaz adı")].length).toBe(18);
  });
});
