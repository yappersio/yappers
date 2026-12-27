import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { getConnectedPeers, parseConnectedPeers } from "./connectedPeersBridge";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const binding = { accountId: "a".repeat(64), localDeviceId: "b".repeat(64), localDeviceGeneration: 1 };
const peer = () => ({ endpointId: "c".repeat(64), accountId: null, deviceId: null, deviceGeneration: null,
  isSibling: false, kind: "unknown", mirrorSpaceName: null, displayName: null,
  paths: ["unknown"], relayHosts: [] as string[], directPaths: [] as string[],
  connectedSinceMs: 5000, purpose: "unknown", purposeAccountId: null, purposeDeviceId: null,
  purposeDeviceGeneration: null, purposeSpaceId: null, purposeSpaceName: null, purposeDisplayName: null,
  connectionCount: 1, rttMs: null });
const snapshot = () => ({ ...binding, capturedAtMs: 1000, available: true, partial: false, settling: false,
  homeRelayHost: "eu-1.relay.yappers.io", privateMode: false, peers: [peer()],
  deviceConnections: [] as unknown[] });
beforeEach(() => vi.mocked(invoke).mockReset());
describe("connected peer native boundary", () => {
  it("keeps an unknown current path distinct from no connection", () => {
    expect(parseConnectedPeers(snapshot(), binding).peers[0]).toEqual(peer());
    expect(parseConnectedPeers(snapshot(), binding)).toMatchObject({
      homeRelayHost: "eu-1.relay.yappers.io", privateMode: false,
    });
  });
  it("retains mixed selected paths and endpoint connection count", () => {
    const value = snapshot(); value.peers[0].paths = ["direct", "relayed"]; value.peers[0].connectionCount = 2;
    expect(parseConnectedPeers(value, binding).peers[0].paths).toEqual(["direct", "relayed"]);
  });
  it("distinguishes unavailable, empty and partial inventories", () => {
    const value = snapshot(); value.peers = []; value.available = false;
    expect(parseConnectedPeers(value, binding).available).toBe(false);
    value.available = true; value.partial = true;
    expect(parseConnectedPeers(value, binding)).toMatchObject({ available: true, partial: true, peers: [] });
  });
  it.each(["accountId", "localDeviceId", "localDeviceGeneration"] as const)("rejects stale reader %s", (key) => {
    const value = snapshot(); Object.assign(value, { [key]: key === "localDeviceGeneration" ? 2 : "d".repeat(64) });
    expect(() => parseConnectedPeers(value, binding)).toThrow("reader changed");
  });
  it("rejects duplicate endpoints without deduplicating distinct devices of one account", () => {
    const value = snapshot(); value.peers.push(peer());
    expect(() => parseConnectedPeers(value, binding)).toThrow("inventory");
    value.peers[1].endpointId = "e".repeat(64);
    expect(parseConnectedPeers(value, binding).peers).toHaveLength(2);
  });
  it.each([{ paths: [] }, { paths: ["direct", "direct"] }, { paths: ["disconnected"] },
    { paths: ["https://relay.invalid"] }])("rejects malformed paths $paths", ({ paths }) => {
    const value = snapshot(); value.peers[0].paths = paths;
    expect(() => parseConnectedPeers(value, binding)).toThrow();
  });
  it("rejects invented sibling identity, inactive generations and raw address fields", () => {
    const value = snapshot(); value.peers[0].isSibling = true;
    expect(() => parseConnectedPeers(value, binding)).toThrow("sibling");
    Object.assign(value.peers[0], { accountId: binding.accountId, deviceId: "f".repeat(64), deviceGeneration: 0 });
    expect(() => parseConnectedPeers(value, binding)).toThrow("zero");
    Object.assign(value.peers[0], { deviceGeneration: 1, directIp: "192.0.2.1" });
    expect(() => parseConnectedPeers(value, binding)).toThrow("shape");
  });
  it("keeps a sibling own device bound to this account", () => {
    const value = snapshot();
    Object.assign(value.peers[0], { kind: "own_device", isSibling: true, accountId: binding.accountId,
      deviceId: "f".repeat(64), deviceGeneration: 1 });
    expect(parseConnectedPeers(value, binding).peers[0]).toMatchObject({ kind: "own_device",
      isSibling: true, accountId: binding.accountId, deviceId: "f".repeat(64) });
    Object.assign(value.peers[0], { accountId: "e".repeat(64) });
    expect(() => parseConnectedPeers(value, binding)).toThrow("sibling");
  });
  it("keeps server kinds and a mirror's Space, and rejects contradictory ones", () => {
    const value = snapshot(); value.peers[0].kind = "mailbox";
    expect(parseConnectedPeers(value, binding).peers[0].kind).toBe("mailbox");
    Object.assign(value.peers[0], { accountId: "e".repeat(64) });
    expect(parseConnectedPeers(value, binding).peers[0]).toMatchObject({ kind: "mailbox" });
    Object.assign(value.peers[0], { kind: "mirror", mirrorSpaceName: "Book club", accountId: "e".repeat(64) });
    expect(parseConnectedPeers(value, binding).peers[0]).toMatchObject({ kind: "mirror", mirrorSpaceName: "Book club" });
    Object.assign(value.peers[0], { mirrorSpaceName: null });
    expect(parseConnectedPeers(value, binding).peers[0]!.mirrorSpaceName).toBeNull();
    Object.assign(value.peers[0], { kind: "unknown", accountId: null, mirrorSpaceName: "Book club" });
    expect(() => parseConnectedPeers(value, binding)).toThrow("mirror");
    Object.assign(value.peers[0], { kind: "closed" });
    expect(() => parseConnectedPeers(value, binding)).toThrow("kind");
  });
  it("parses the local purpose, real relay host and direct-path class, never an address", () => {
    const value = snapshot();
    Object.assign(value.peers[0], { paths: ["direct", "relayed"], relayHosts: ["eu-1.relay.yappers.io"],
      directPaths: ["direct_lan"], purpose: "space_member", purposeAccountId: "e".repeat(64),
      purposeDeviceId: "f".repeat(64), purposeDeviceGeneration: 1, purposeSpaceId: "9".repeat(64),
      purposeSpaceName: "Book club", purposeDisplayName: "Ada" });
    const parsed = parseConnectedPeers(value, binding).peers[0]!;
    expect(parsed).toMatchObject({ kind: "unknown", purpose: "space_member",
      relayHosts: ["eu-1.relay.yappers.io"], directPaths: ["direct_lan"], purposeDisplayName: "Ada" });
    Object.assign(value.peers[0], { relayHosts: ["192.0.2.1"] });
    expect(() => parseConnectedPeers(value, binding)).toThrow("host");
    Object.assign(value.peers[0], { relayHosts: ["eu-1.relay.yappers.io:8443"] });
    expect(() => parseConnectedPeers(value, binding)).toThrow("host");
    Object.assign(value.peers[0], { kind: "person", accountId: "e".repeat(64), isSibling: false,
      paths: ["relayed"], relayHosts: [], directPaths: ["direct_lan"] });
    expect(() => parseConnectedPeers(value, binding)).toThrow("direct");
  });
  it("requires a boolean settling flag", () => {
    expect(parseConnectedPeers({ ...snapshot(), settling: true }, binding).settling).toBe(true);
    for (const settling of [undefined, null, 1, "true"]) {
      expect(() => parseConnectedPeers({ ...snapshot(), settling }, binding)).toThrow();
    }
  });
  it("rejects zero current connections and a populated unavailable inventory", () => {
    const value = snapshot(); value.peers[0].connectionCount = 0;
    expect(() => parseConnectedPeers(value, binding)).toThrow("no connection");
    value.peers[0].connectionCount = 1; value.available = false;
    expect(() => parseConnectedPeers(value, binding)).toThrow("inventory");
  });
  it("checks expected bindings before native invocation and binds the actual command result", async () => {
    await expect(getConnectedPeers({ ...binding, localDeviceGeneration: 0 })).rejects.toThrow("zero");
    expect(invoke).not.toHaveBeenCalled();
    vi.mocked(invoke).mockResolvedValue(snapshot());
    await expect(getConnectedPeers(binding)).resolves.toMatchObject(snapshot());
    expect(invoke).toHaveBeenCalledExactlyOnceWith("get_connected_peers");
  });
});

describe("device connection observations", () => {
  it("requires the observation list and parses current device generations separately", () => {
    const { deviceConnections: _, ...missing } = snapshot();
    expect(() => parseConnectedPeers(missing, binding)).toThrow();
    const observed = { ...snapshot(), deviceConnections: [{ deviceId: "f".repeat(64), deviceGeneration: 1, online: false, lastSeenMs: 1000 },
      { deviceId: "f".repeat(64), deviceGeneration: 2, online: null, lastSeenMs: null }] };
    expect(parseConnectedPeers(observed, binding).deviceConnections).toEqual(observed.deviceConnections);
  });
  it("rejects duplicate subjects, zero generations, invented timestamps and undeclared route metadata", () => {
    const row = { deviceId: "f".repeat(64), deviceGeneration: 1, online: false, lastSeenMs: null };
    for (const rows of [[row, row], [{ ...row, deviceGeneration: 0 }], [{ ...row, lastSeenMs: Number.NaN }], [{ ...row, issuedAtMs: 1000 }]]) {
      expect(() => parseConnectedPeers({ ...snapshot(), deviceConnections: rows }, binding)).toThrow();
    }
  });
});
