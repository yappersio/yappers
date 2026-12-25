import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { automaticPhotoAllowed } from "../../shared/files/autoDownloadPolicy";
import { settle } from "../../test/settle";
import { dmPhotoDownloads, reportDmPhotoDownloads } from "./dmPhotoDownloads";

vi.mock("../../bridge/dmAttachmentsBridge", () => ({ setDmPhotoDownloads: vi.fn() }));

const world = vi.hoisted(() => ({
  choice: "trusted" as "everyone" | "trusted" | "wifi" | "never", mobile: false,
  network: "unknown" as "wifi" | "cellular" | "offline" | "unknown", listeners: new Set<() => void>(),
}));
vi.mock("../../shared/files/autoDownloadPolicy", async (original) => {
  const real = await original<typeof import("../../shared/files/autoDownloadPolicy")>();
  return {
    ...real,
    photoAutoDownload: () => world.choice,
    canAutomaticallyDownloadPhoto: (trustedSender: boolean) => real.automaticPhotoAllowed(world.choice, { ...world, trustedSender }),
    subscribeAutoDownloadPolicy: (listener: () => void) => {
      world.listeners.add(listener);
      return () => world.listeners.delete(listener);
    },
  };
});

const changed = () => { for (const listener of world.listeners) listener(); };

beforeEach(() => Object.assign(world, { choice: "trusted", mobile: false, network: "unknown" }));
afterEach(() => world.listeners.clear());

it("never allows the app more than the tile's own first try", () => {
  for (const choice of ["everyone", "trusted", "wifi", "never"] as const) {
    for (const mobile of [false, true]) {
      for (const network of ["wifi", "cellular", "offline", "unknown"] as const) {
        Object.assign(world, { choice, mobile, network });
        const told = dmPhotoDownloads();
        const name = `${choice}, ${mobile ? "phone" : "computer"}, ${network}`;
        expect(told === "friends" || told === "everyone", name).toBe(automaticPhotoAllowed(choice, { mobile, network, trustedSender: true }));
        expect(told === "everyone", name).toBe(automaticPhotoAllowed(choice, { mobile, network, trustedSender: false }));
        expect(told === "off", name).toBe(choice === "never");
      }
    }
  }
});

it("reports at the start and at every change, once each, and again after a report that failed", async () => {
  const report = vi.fn(async (_choice: string) => undefined);
  const stop = reportDmPhotoDownloads(report);
  changed();
  Object.assign(world, { mobile: true, choice: "wifi", network: "cellular" });
  changed();
  world.network = "wifi";
  report.mockRejectedValueOnce(new Error("busy"));
  changed();
  await settle();
  changed();
  world.choice = "never";
  changed();
  expect(report.mock.calls.map(([choice]) => choice)).toEqual(["friends", "paused", "friends", "friends", "off"]);
  stop();
  expect(world.listeners.size).toBe(0);
});
