import { expect, it, vi } from "vitest";
const io = vi.hoisted(() => ({ fingerprint: vi.fn(), preview: vi.fn() }));
vi.mock("./inboxInvites", () => ({ inviteFingerprint: io.fingerprint }));
vi.mock("../../features/messageBody/invitePreviewSession", () => ({
  invitePreviewSessions: {
    getSnapshot: () => ({ accountId: "a".repeat(64), cache: { load: io.preview } }),
  },
}));
import { createHarness } from "./notificationHarness";
import { ALICE, ME, directMessage } from "./notificationFixtures";
it("invite fingerprint/preview cannot delay that notice or later messages", async () => {
  let resolveHash: (value: string) => void = () => {};
  let resolvePreview: (value: { spaceId: string }) => void = () => {};
  io.fingerprint.mockImplementation(
    () =>
      new Promise((resolve) => {
        resolveHash = resolve;
      }),
  );
  io.preview.mockImplementation(
    () =>
      new Promise((resolve) => {
        resolvePreview = resolve;
      }),
  );
  const harness = createHarness(),
    emit = vi.fn(),
    enrich = vi.fn();
  harness.deps.emit = emit;
  harness.deps.enrichInvite = enrich;
  await harness.start();
  try {
    harness.world.directPages.set(ALICE, [
      directMessage({ archiveSeq: "1", text: `yapinvite1:${"A".repeat(20)}` }),
    ]);
    await harness.emit([{ kind: "conversation", peerAccountId: ALICE }]);
    expect(emit).toHaveBeenCalledTimes(1);
    expect(emit.mock.calls[0][0].source.space).toBeNull();
    harness.world.directPages.set(ALICE, [directMessage({ archiveSeq: "2", text: "later" })]);
    await harness.emit([{ kind: "conversation", peerAccountId: ALICE }]);
    expect(emit).toHaveBeenCalledTimes(2);
    expect(enrich).not.toHaveBeenCalled();
    resolveHash("hash");
    resolvePreview({ spaceId: "space" });
    await harness.settle();
    expect(enrich).toHaveBeenCalledWith(`direct:${ALICE}:1`, { linkHash: "hash", space: "space" });
  } finally {
    harness.engine.stop();
  }
});
