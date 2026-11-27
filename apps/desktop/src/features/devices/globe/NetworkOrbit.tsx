// The Devices screen's live connection view. WebGPU draws vgpu's particle-orbit scene fed with
// this device's connections; without WebGPU (Linux WebKitGTK, older WebKit) the three.js view
// takes over with the same model. Both load only when the Devices screen opens, so no other
// screen pays for them. A ping and its echo fly to each connected peer on every refresh, timed
// by its measured round trip.

import { useEffect, useMemo, useRef } from "react";
import { useStore } from "zustand";
import type { ConnectedPeersSnapshot } from "../../../bridge/connectedPeersBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../../shared/theme/applyAppearance";
import { orbitModel } from "./globeModel";
import type { OrbitPalette, OrbitScene, OrbitStyle, OrbitText } from "./orbitScene";

export function orbitStyleFor(experience: string): OrbitStyle {
  if (experience === "relay" || experience === "terminal") return "wire";
  if (experience === "night" || experience === "lens") return "neon";
  return "soft";
}

function readPalette(element: HTMLElement, style: OrbitStyle): OrbitPalette {
  const css = getComputedStyle(element);
  const token = (name: string, fallback: string) => css.getPropertyValue(name).trim() || fallback;
  const accent = token("--hub-accent", "#c8f031");
  const info = token("--hub-info", "#7cc8ff");
  const warning = token("--hub-warning", "#f0b43c");
  return {
    accent,
    relay: warning,
    device: info,
    text: token("--hub-text-primary", "#ffffff"),
    muted: token("--hub-text-tertiary", "#8a9080"),
    core: style === "wire" ? accent : style === "neon" ? info : warning,
  };
}

function reducedMotion(): boolean {
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches ||
    document.documentElement.dataset.hubMotion === "reduced";
}

export function NetworkOrbit({ snapshot, names, youLabel, offlineDevices }: {
  snapshot: ConnectedPeersSnapshot;
  names: ReadonlyMap<string, string>;
  youLabel: string;
  offlineDevices: readonly { id: string; label: string }[];
}) {
  const { messages } = useI18n();
  const text = messages.devices;
  const host = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const scene = useRef<OrbitScene | null>(null);
  const experience = useStore(appliedAppearanceStore, (state) => state.effective.experience);
  const style = orbitStyleFor(experience);
  const model = useMemo(() => orbitModel({ snapshot, names, youLabel, homeRelay: null, offlineDevices }),
    [snapshot, names, youLabel, offlineDevices]);
  const modelRef = useRef(model);
  modelRef.current = model;
  const orbitText: OrbitText = useMemo(() => ({ you: youLabel, relayVia: text.orbitRelayVia, direct: text.orbitDirect,
    offline: text.orbitOffline, rtt: text.orbitRtt, gate: text.orbitGate }), [text, youLabel]);

  // Start once per style family: WebGPU first, the three.js view if it cannot start.
  useEffect(() => {
    const element = host.current, surface = canvas.current;
    if (element === null || surface === null) return;
    let cancelled = false;
    let current: OrbitScene | null = null;
    const palette = readPalette(element, style);
    const startWebGl = async () => {
      const { createOrbitScene } = await import("./orbitScene");
      if (cancelled) return;
      const fresh = document.createElement("canvas");
      fresh.className = surface.className;
      surface.replaceWith(fresh);
      canvas.current = fresh;
      current = createOrbitScene(fresh, element, { style, palette, reducedMotion: reducedMotion(), text: orbitText });
      current.setModel(modelRef.current);
      scene.current = current;
    };
    const start = async () => {
      if (navigator.gpu === undefined) { await startWebGl(); return; }
      const { createGpuOrbit } = await import("./webgpu/renderer");
      if (cancelled) return;
      current = createGpuOrbit(surface, element, { style, palette, reducedMotion: reducedMotion(), text: orbitText,
        onFailure: (error) => { console.warn("[orbit] WebGPU view failed, using WebGL", error); if (!cancelled) void startWebGl(); } });
      current.setModel(modelRef.current);
      scene.current = current;
    };
    void start();
    return () => {
      cancelled = true;
      current?.destroy();
      scene.current = null;
    };
    // The scene reads the model through modelRef; a new model is pushed by the effect below.
  }, [style, orbitText]);

  useEffect(() => {
    scene.current?.setModel(model);
  }, [model]);

  // A ping out and its echo back for each connected peer on every refresh, timed by its round trip.
  useEffect(() => {
    const timers: ReturnType<typeof setTimeout>[] = [];
    snapshot.peers.forEach((peer, index) => {
      timers.push(setTimeout(() => {
        scene.current?.packet(peer.endpointId, "out");
        timers.push(setTimeout(() => scene.current?.packet(peer.endpointId, "in"), 900 + Math.min(1500, peer.rttMs ?? 120)));
      }, index * 260));
    });
    return () => { for (const timer of timers) clearTimeout(timer); };
  }, [snapshot]);

  return <div ref={host} className="network-orbit" data-orbit-style={style} role="img" aria-label={text.orbitLabel}>
    <canvas ref={canvas} className="network-orbit-canvas" />
  </div>;
}
