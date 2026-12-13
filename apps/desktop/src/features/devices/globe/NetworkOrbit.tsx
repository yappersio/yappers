// The Devices screen's live connection view. WebGPU draws vgpu's particle-orbit scene fed with
// this device's connections; without WebGPU (Linux WebKitGTK, older WebKit) the three.js view
// takes over with the same model. Both load only when the Devices screen opens, so no other
// screen pays for them. The page sends packets through `controller`.

import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../../shared/ui/primitive/HubCallout";
import { useEffect, useMemo, useRef, useState } from "react";
import { useStore } from "zustand";
import type { ConnectedPeersSnapshot } from "../../../bridge/connectedPeersBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../../shared/theme/applyAppearance";
import { orbitFamilyForLook } from "../../../shared/theme/experiences";
import { ORBIT_FAMILY } from "../../../shared/theme/orbitStyle";
import { currentTheme, themeStateStore } from "../../../shared/theme/themeState";
import { orbitModel } from "./globeModel";
import type { OrbitPalette, OrbitScene, OrbitStyle, OrbitText } from "./orbitScene";

function luminance(css: string): number {
  const probe = document.createElement("canvas").getContext("2d");
  if (probe === null) return 0;
  probe.fillStyle = css;
  const value = probe.fillStyle;
  if (value.startsWith("#") && value.length === 7) {
    return (parseInt(value.slice(1, 3), 16) * 0.2126 + parseInt(value.slice(3, 5), 16) * 0.7152 +
      parseInt(value.slice(5, 7), 16) * 0.0722) / 255;
  }
  const match = /rgba?\((\d+),\s*(\d+),\s*(\d+)/u.exec(value);
  return match === null ? 0 : (Number(match[1]) * 0.2126 + Number(match[2]) * 0.7152 +
    Number(match[3]) * 0.0722) / 255;
}

function readPalette(element: HTMLElement, style: OrbitStyle): OrbitPalette {
  const css = getComputedStyle(element);
  const token = (name: string, fallback: string) => css.getPropertyValue(name).trim() || fallback;
  const accent = token("--hub-accent", "#c8f031");
  const info = token("--hub-info", "#7cc8ff");
  const warning = token("--hub-warning", "#f0b43c");
  const text = token("--hub-text-primary", "#ffffff");
  const muted = token("--hub-text-tertiary", "#8a9080");
  return {
    accent,
    relay: muted,
    device: text,
    text,
    muted,
    core: style === ORBIT_FAMILY.sky || style === ORBIT_FAMILY.horizon ? warning : accent,
    paper: token("--hub-bg-window", "#101010"),
    ink: token("--hub-accent", accent),
    info,
    warning,
    onArt: token("--hub-text-on-art", text),
  };
}

function reducedMotion(): boolean {
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches ||
    document.documentElement.dataset.hubMotion === "reduced";
}

/** What the page drives the view with: one packet between this device and a peer. */
export interface OrbitController {
  packet(endpointId: string, direction: "in" | "out"): void;
}

/** Import errors, synchronous setup errors and later GPU failures converge here. */
export async function launchOrbit(
  startGpu: (lost: () => Promise<void>) => Promise<void>,
  startGl: () => Promise<void>,
  failed: () => void,
) {
  let gl: Promise<void> | undefined;
  const useGl = () => gl ??= startGl().catch(failed);
  try { await startGpu(useGl); } catch { await useGl(); }
}

export function NetworkOrbit({ snapshot, names, youLabel, offlineDevices, controller }: {
  controller?: { current: OrbitController | null };
  snapshot: ConnectedPeersSnapshot;
  names: ReadonlyMap<string, string>;
  youLabel: string;
  offlineDevices: readonly { id: string; label: string }[];
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.devices;
  const host = useRef<HTMLDivElement>(null);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const scene = useRef<OrbitScene | null>(null);
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const theme = useStore(themeStateStore, (state) => currentTheme(state));
  const style = orbitFamilyForLook(look);
  const model = useMemo(() => orbitModel({ snapshot, names, youLabel,
    homeRelayHost: snapshot.homeRelayHost, offlineDevices }),
  [snapshot, names, youLabel, offlineDevices]);
  const modelRef = useRef(model);
  modelRef.current = model;
  const orbitText: OrbitText = useMemo(() => ({ you: youLabel, relayVia: text.orbitRelayVia, direct: text.orbitDirect,
    directLan: text.connectedDirectLan, directInternet: text.connectedDirectInternet,
    offline: text.orbitOffline, rtt: text.orbitRtt, gate: text.orbitGate,
    since: (ms: number) => `${text.connectedSince}: ${new Date(ms).toLocaleTimeString(localeTag, { hour12: false })}` }),
  [text, youLabel, localeTag]);

  // Start once per style family: WebGPU first, the three.js view if it cannot start.
  useEffect(() => {
    const element = host.current;
    if (element === null) return;
    const surface = document.createElement("canvas");
    surface.className = "network-orbit-canvas";
    element.replaceChildren(surface);
    setFailed(false);
    let cancelled = false;
    let current: OrbitScene | null = null;
    const palette = readPalette(element, style);
    const stage = element.parentElement;
    if (stage !== null) {
      const artMap = style !== ORBIT_FAMILY.terminal && style !== ORBIT_FAMILY.pixel;
      const mapInk = artMap ? palette.onArt : palette.text;
      const mapHalo = artMap
        ? (luminance(palette.paper) <= luminance(palette.text) ? palette.paper : palette.text)
        : palette.paper;
      stage.dataset.orbitStyle = style;
      stage.style.setProperty("--orbit-ink", mapInk);
      stage.style.setProperty("--orbit-ink-muted", `color-mix(in srgb, ${mapInk} 64%, transparent)`);
      stage.style.setProperty("--orbit-shade", mapHalo);
    }
    const startWebGl = async () => {
      const start = performance.now();
      const { createOrbitScene } = await import("./orbitScene");
      console.info("Device map WebGL import ms", performance.now() - start);
      if (cancelled) return;
      const fresh = document.createElement("canvas");
      fresh.className = surface.className;
      surface.replaceWith(fresh);
      scene.current = null;
      current = createOrbitScene(fresh, element, { style, palette, reducedMotion: reducedMotion(), text: orbitText });
      current.setModel(modelRef.current);
      element.dataset.orbitRenderer = "webgl";
      scene.current = current;
    };
    const start = async (lost: () => Promise<void>) => {
      if (navigator.gpu === undefined) return lost();
      const start = performance.now();
      const { createGpuOrbit } = await import("./webgpu/renderer");
      console.info("Device map WebGPU import ms", performance.now() - start);
      if (cancelled) return;
      current = createGpuOrbit(surface, element, { style, palette, reducedMotion: reducedMotion(), text: orbitText,
        onFailure: (error) => { if (import.meta.env.DEV) console.warn("WebGPU orbit unavailable", error); if (!cancelled) { current = null; scene.current = null; void lost(); } } });
      current.setModel(modelRef.current);
      element.dataset.orbitRenderer = "webgpu";
      scene.current = current;
    };
    void launchOrbit(start, startWebGl, () => {
      if (cancelled) return;
      setFailed(true);
      scene.current = null;
      current?.destroy();
      current = null;
    });
    return () => {
      cancelled = true;
      scene.current = null;
      current?.destroy();
      current = null;
    };
    // The scene reads the model through modelRef; a new model is pushed by the effect below.
  }, [style, orbitText, theme, attempt]);

  useEffect(() => {
    scene.current?.setModel(model);
  }, [model]);

  useEffect(() => {
    if (controller === undefined) return;
    controller.current = { packet: (id, direction) => scene.current?.packet(id, direction) };
    return () => { controller.current = null; };
  }, [controller]);

  return <>
    <div ref={host} className="network-orbit" data-orbit-style={style} role="img" hidden={failed} aria-label={text.orbitLabel} />
    {failed && <HubCallout tone="warning" title={text.orbitFailed}
      actions={<HubButton size="sm" variant="secondary" onClick={() => setAttempt(value => value + 1)}>
        {messages.common.retry}
      </HubButton>} />}
  </>;
}
