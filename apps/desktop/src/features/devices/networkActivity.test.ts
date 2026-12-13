import { expect, it } from "vitest";
import source from "./ConnectedPeers.tsx?raw";

it("does not schedule packets or log entries on a device snapshot", () => {
  const activity = source.slice(source.indexOf("function useActivity("), source.indexOf("return lines;"));
  expect(activity).toContain("listenForDmTyping");
  expect(activity).toContain("listenForInvalidations");
  expect(activity).toContain("subscribeReadReceipts");
  expect(activity).not.toMatch(/setTimeout|setInterval|logPing|logEcho/);
});
