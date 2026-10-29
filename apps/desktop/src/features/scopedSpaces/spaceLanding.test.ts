import { expect, it } from "vitest";
import { viewedSceneChannel } from "./spaceLanding";

it("publishes the embedded call conversation and restores route/hidden presence", () => {
  expect(viewedSceneChannel(true, "voice", "text")).toBe("text");
  expect(viewedSceneChannel(true, "voice", null)).toBe("voice");
  expect(viewedSceneChannel(false, "voice", "text")).toBeNull();
  expect(viewedSceneChannel(true, "other-text", null)).toBe("other-text");
  expect(viewedSceneChannel(false, null, null)).toBeNull();
});
