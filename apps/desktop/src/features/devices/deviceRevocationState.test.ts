import { describe, expect, it, vi } from "vitest";
import { createDeviceRevocationState, subscribeDeviceAuthorityChanges } from "./deviceRevocationState";
import { createCanonicalStore } from "../../state/canonical/canonicalStore";
import { buildPreviewWorld } from "../../../e2e/preview/index.mjs";
import type { CurrentSession } from "../../state/session/currentSession";
import type { CurrentDeviceRevocation } from "../../bridge/deviceRevocationBridge";
const binding = { accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1,
  sessionId: "1", networkGeneration: "1" };
const proof = (revoked = true): CurrentDeviceRevocation => ({ ...binding, revoked, reason: revoked ? "device_revoked" : null });
const settle = async () => { await Promise.resolve(); await Promise.resolve(); };
function fixture() {
  let serial = 1, current: CurrentSession | null = null, changed = () => {};
  const session = () => { const epoch = serial; return { ...binding, epoch, current: () => current?.epoch === epoch }; };
  current = session();
  const events: Array<(status: CurrentDeviceRevocation) => void> = [];
  const reads: Array<{ resolve(value: CurrentDeviceRevocation): void; reject(error: unknown): void }> = [];
  const notify = vi.fn(), stopped = vi.fn();
  const state = createDeviceRevocationState({ session: () => current,
    subscribeSession(listener) { changed = listener; return () => {}; },
    read: () => new Promise((resolve, reject) => reads.push({ resolve, reject })),
    listen: async (listener) => { events.push(listener); return stopped; },
  });
  return { state, reads, events, notify, stopped, snapshot: () => changed(),
    start: async () => { state.start(notify); await settle(); },
    aba() { current = null; changed(); serial++; current = session(); changed(); } };
}
describe("current device revocation proof owner", () => {
  it("ignores unrelated canonical update bursts but wakes once for a manifest/identity change", () => {
    const canonical = createCanonicalStore();
    let snapshot = buildPreviewWorld("default").snapshot;
    canonical.getState().acceptSnapshot(snapshot);
    let session: CurrentSession = { ...binding, epoch: 1, current: () => true }, identityChanged = () => {};
    const wake = vi.fn();
    const stop = subscribeDeviceAuthorityChanges(wake, { canonical: canonical.getState, subscribeCanonical: canonical.subscribe,
      session: () => session, subscribeSession(listener) { identityChanged = listener; return () => {}; } });
    for (let index = 0; index < 100; index++) {
      canonical.getState().beginRefresh(); snapshot = { ...snapshot, revision: snapshot.revision + 1 };
      canonical.getState().acceptSnapshot(snapshot);
    }
    expect(wake).not.toHaveBeenCalled();
    if (snapshot.account.state !== "ready") throw new Error("fixture");
    snapshot = { ...snapshot, revision: snapshot.revision + 1,
      account: { ...snapshot.account, devices: { ...snapshot.account.devices, manifestId: "f".repeat(64) } } };
    canonical.getState().acceptSnapshot(snapshot); expect(wake).toHaveBeenCalledTimes(1);
    session = { ...session, epoch: 2 }; identityChanged();
    canonical.getState().beginRefresh(); expect(wake).toHaveBeenCalledTimes(2); stop();
  });
  it("repairs a missed event on snapshot refresh and notifies once across reopen", async () => {
    const f = fixture(); await f.start(); f.reads[0]!.resolve(proof(false)); await settle();
    f.snapshot(); f.reads[1]!.resolve(proof()); await settle();
    expect(f.state.getSnapshot()?.revoked).toBe(true); expect(f.notify).toHaveBeenCalledOnce();
    f.events[0]!(proof()); f.reads[2]!.resolve(proof()); await settle(); expect(f.notify).toHaveBeenCalledOnce();
    f.state.stop(); await f.start(); f.reads[3]!.resolve(proof()); await settle(); expect(f.notify).toHaveBeenCalledOnce(); f.state.stop();
  });
  it("never trusts an event alone, or a different generation as this-device proof", async () => {
    const f = fixture(); await f.start(); f.reads[0]!.resolve(proof(false)); await settle();
    f.events[0]!({ ...proof(), localDeviceGeneration: 2 }); expect(f.reads).toHaveLength(1);
    f.events[0]!(proof()); expect(f.state.getSnapshot()?.revoked).toBe(false);
    f.reads[1]!.resolve(proof(false)); await settle(); expect(f.notify).not.toHaveBeenCalled(); f.state.stop();
  });
  it.each(["success", "failure"])("drops old %s across lock/account ABA without touching the new read", async (kind) => {
    const f = fixture(); await f.start(); f.aba(); expect(f.reads).toHaveLength(1);
    if (kind === "success") f.reads[0]!.resolve(proof()); else f.reads[0]!.reject(new Error("old"));
    await settle(); expect(f.reads).toHaveLength(2); expect(f.state.getSnapshot()).toBeNull(); expect(f.notify).not.toHaveBeenCalled();
    f.reads[1]!.resolve(proof()); await settle(); expect(f.notify).toHaveBeenCalledOnce(); f.state.stop();
  });
  it("coalesces event bursts and rejects queued callbacks from a stopped owner", async () => {
    const f = fixture(); await f.start(); const oldEvent = f.events[0]!;
    for (let index = 0; index < 50; index++) oldEvent(proof());
    expect(f.reads).toHaveLength(1); f.reads[0]!.resolve(proof()); await settle();
    expect(f.reads).toHaveLength(2); expect(f.notify).not.toHaveBeenCalled();
    f.reads[1]!.resolve(proof()); await settle(); expect(f.notify).toHaveBeenCalledOnce();
    f.state.stop(); await f.start(); oldEvent(proof()); expect(f.reads).toHaveLength(3); f.state.stop();
  });
});
