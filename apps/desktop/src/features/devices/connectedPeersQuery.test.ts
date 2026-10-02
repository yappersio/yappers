import { describe, expect, it } from "vitest";
import type { ConnectedPeersSnapshot } from "../../bridge/connectedPeersBridge";
import { connectedBindingKey } from "./connectedPeersModel";
import { createConnectedPeersQuery } from "./connectedPeersQuery";

const binding = { accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1 };
const result = (at: number): ConnectedPeersSnapshot => ({ ...binding, capturedAtMs: at, available: true, partial: false, peers: [] });
function fixture() {
  let identity: string | null = connectedBindingKey(binding), visible = true;
  const listeners = new Set<() => void>();
  const requests: { resolve(value: ConnectedPeersSnapshot): void; reject(error: unknown): void }[] = [];
  const query = createConnectedPeersQuery(binding, { identity: () => identity, visible: () => visible,
    subscribeIdentity: (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    read: () => new Promise((resolve, reject) => requests.push({ resolve, reject })) });
  return { query, requests, listeners, hide() { visible = false; }, show() { visible = true; },
    change(value: string | null) { identity = value; for (const listener of listeners) listener(); } };
}
const settle = async () => { await Promise.resolve(); await Promise.resolve(); };

describe("current connection query lifetime", () => {
  it.each(["success", "error"])("rejects old %s after coalesced A→B→A without clearing the new load", async (kind) => {
    const f = fixture(); f.query.start();
    f.change("B"); f.change(connectedBindingKey(binding));
    expect(f.requests).toHaveLength(2);
    if (kind === "success") f.requests[0].resolve(result(1)); else f.requests[0].reject(new Error("old failure"));
    await settle(); expect(f.query.getSnapshot()).toMatchObject({ pending: true, snapshot: null, errorCode: null });
    f.requests[1].resolve(result(2)); await settle();
    expect(f.query.getSnapshot()).toMatchObject({ pending: false, snapshot: { capturedAtMs: 2 } }); f.query.stop();
  });
  it("invalidates a lock/unlock lifetime and disposes its subscriptions on unmount", async () => {
    const f = fixture(); f.query.start(); f.change(null); f.change(connectedBindingKey(binding));
    f.query.stop(); expect(f.listeners.size).toBe(0);
    f.requests[0].resolve(result(1)); f.requests[1].resolve(result(2)); await settle();
    expect(f.query.getSnapshot()).toMatchObject({ pending: false, snapshot: null, status: "idle" });
  });
  it("does not poll while hidden or duplicate a running request; background failure keeps last reading", async () => {
    const f = fixture(); f.hide(); f.query.start(); await f.query.refresh(); expect(f.requests).toHaveLength(0);
    f.show(); const first = f.query.refresh(); await f.query.refresh(); expect(f.requests).toHaveLength(1);
    f.requests[0].resolve(result(7)); await first;
    const second = f.query.refresh(); expect(f.query.getSnapshot()).toMatchObject({ status: "ready", pending: true });
    f.requests[1].reject(new Error("refresh failed")); await second;
    expect(f.query.getSnapshot()).toMatchObject({ status: "degraded", pending: false, snapshot: { capturedAtMs: 7 } });
    f.query.stop();
  });
});
