// The Devices orbit view's model. This device is the core; every connected person or device
// circles it on its own tilted orbit, whose radius shows the round trip (a closer orbit is a
// faster link). Our relays sit on the outer ring as gates; a relayed link's packets pass through
// its gate. Nothing about where anyone is ever reaches this model: no address, no place.

import type { ConnectedPeersSnapshot } from "../../../bridge/connectedPeersBridge";

export interface OrbitRelay {
  id: string;
  host: string;
  /** Where the gate sits on the outer ring, in turns. */
  turn: number;
}

/** Our public relays (crates/hub-net/src/relays.rs). */
export const ORBIT_RELAYS: readonly OrbitRelay[] = [
  { id: "eu-1", host: "eu-1.relay.yappers.io", turn: 0.12 },
  { id: "us-1", host: "us-1.relay.yappers.io", turn: 0.62 },
];

export type OrbitNodeKind = "device" | "person" | "unknown";
export type OrbitPath = "direct" | "relay" | "offline";

export interface OrbitNode {
  id: string;
  label: string;
  kind: OrbitNodeKind;
  path: OrbitPath;
  /** The relay a relayed link goes through. */
  relay: string | null;
  rttMs: number | null;
  /** Orbit radius in scene units, from the round trip. */
  radius: number;
  /** Orbit plane tilt and turn, radians, stable per id. */
  tilt: number;
  node: number;
  /** Starting phase in turns, stable per id. */
  phase: number;
}

export interface OrbitModel {
  youLabel: string;
  homeRelay: string;
  nodes: OrbitNode[];
  relays: readonly OrbitRelay[];
}

function hash(text: string): number {
  let value = 2166136261;
  for (let index = 0; index < text.length; index += 1) {
    value ^= text.charCodeAt(index);
    value = Math.imul(value, 16777619);
  }
  return value >>> 0;
}

export const ORBIT_INNER = 1.6;
export const ORBIT_OUTER = 4.2;
export const ORBIT_OFFLINE = 4.8;

/** 1 ms sits on the inner orbit, 1 s and more on the outer one, on a log scale. */
export function orbitRadius(rttMs: number | null): number {
  if (rttMs === null) return (ORBIT_INNER + ORBIT_OUTER) / 2;
  const t = Math.min(1, Math.max(0, Math.log10(Math.max(1, rttMs)) / 3));
  return ORBIT_INNER + t * (ORBIT_OUTER - ORBIT_INNER);
}

export interface OrbitInput {
  snapshot: ConnectedPeersSnapshot;
  names: ReadonlyMap<string, string>;
  youLabel: string;
  /** This device's home relay id, when known; the first relay otherwise. */
  homeRelay: string | null;
  /** This account's other devices that are not connected right now. */
  offlineDevices: readonly { id: string; label: string }[];
}

function orbitOf(id: string) {
  const value = hash(id);
  return {
    tilt: (((value & 0xff) / 0xff) - 0.5) * 1.3,
    node: (((value >>> 8) & 0xff) / 0xff) * Math.PI * 2,
    phase: ((value >>> 16) & 0xffff) / 0xffff,
  };
}

export function orbitModel(input: OrbitInput): OrbitModel {
  const home = ORBIT_RELAYS.find((relay) => relay.id === input.homeRelay) ?? ORBIT_RELAYS[0]!;
  const nodes: OrbitNode[] = input.snapshot.peers.map((peer) => {
    const relayed = !peer.paths.includes("direct") && peer.paths.includes("relayed");
    return {
      id: peer.endpointId,
      label: input.names.get(peer.endpointId) ?? "",
      kind: peer.isSibling ? "device" : peer.accountId !== null ? "person" : "unknown",
      path: relayed ? "relay" : "direct",
      relay: relayed ? home.id : null,
      rttMs: peer.rttMs,
      radius: orbitRadius(peer.rttMs),
      ...orbitOf(peer.endpointId),
    };
  });
  for (const device of input.offlineDevices) {
    nodes.push({ id: `offline:${device.id}`, label: device.label, kind: "device", path: "offline", relay: null,
      rttMs: null, radius: ORBIT_OFFLINE, ...orbitOf(device.id) });
  }
  return { youLabel: input.youLabel, homeRelay: home.id, nodes, relays: ORBIT_RELAYS };
}
