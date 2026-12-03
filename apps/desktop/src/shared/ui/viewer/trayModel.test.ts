import { describe, expect, it } from "vitest";

import { ATTACHMENT_MAX_FILE_BYTES, trayProblem } from "./trayModel";

describe("trayProblem", () => {
  it("accepts a file of any size up to the limit", () => {
    expect(trayProblem(1)).toBeNull();
    expect(trayProblem(5 * 1_048_576)).toBeNull();
    expect(trayProblem(ATTACHMENT_MAX_FILE_BYTES)).toBeNull();
  });

  it("marks an empty file and one over the limit, which the send would refuse", () => {
    expect(trayProblem(0)).toBe("empty");
    expect(trayProblem(ATTACHMENT_MAX_FILE_BYTES + 1)).toBe("too_large");
  });

  it("keeps the limit the backend's: 1 MiB x (2^22 - 64) chunks less a 366-byte identity", () => {
    expect(ATTACHMENT_MAX_FILE_BYTES).toBe(1_048_576 * (2 ** 22 - 64) - 366);
  });
});
