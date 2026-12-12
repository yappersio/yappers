// The WebGPU orbit view, built on vgpu's particle-orbit example (MIT, see LICENSE.vgpu): the
// example's nebula, light-seeking dust, radiance field, bloom and CRT finish, with its four fixed
// orbs replaced by this device's connections. Each connected peer is a light on its own orbit
// (radius from its round trip), packets fly as sparks, relayed ones through a relay gate. Labels
// and hover are DOM, placed with the same orbit maths the shaders use.

import {
  clock,
  frameLoop,
  surface,
  type Bundle,
  type Gpu,
  type Surface,
} from "vgpu";

import {
  createEffects,
  createTargets,
  destroyTargets,
  prewarm,
  recordScene,
  renderChain,
  setBindings,
  setLights,
  setLook,
  setPointer,
  setTime,
  type LightsUniform,
  type LookUniform,
} from "./pipeline";
import { ORBIT_FAMILY } from "../../../../shared/theme/orbitStyle";
import { createDust, type Dust } from "./dust";
import { placeOrbitLabels, truncateOrbitLabel, type OrbitLabelPlacement } from "../orbitLabels";
import {
  createRadiance,
  destroyRadiance,
  prewarmRadiance,
  setRadianceLights,
  type Radiance,
} from "./radiance";
import type { OrbitModel, OrbitNode } from "../globeModel";
import type { OrbitPalette, OrbitScene, OrbitStyle, OrbitText } from "../orbitScene";

const MAX_LIGHTS = 8;
const MAX_SPARKS = 16;
const FOCAL_PX = 360;
const HALF_HEIGHT_PX = 240;
const GATES: [number, number, number][] = [
  [-1.75, 0.95, 3.2],
  [1.8, -0.85, 3.2],
  [0.25, 1.9, 3.1],
  [-0.3, -1.9, 3.1],
];

type Vec4 = [number, number, number, number];

function rgb(css: string, alpha = 1): Vec4 {
  const probe = document.createElement("canvas").getContext("2d");
  if (probe === null) return [1, 1, 1, alpha];
  probe.fillStyle = css;
  const hex = probe.fillStyle;
  if (hex.startsWith("#") && hex.length === 7) {
    return [parseInt(hex.slice(1, 3), 16) / 255, parseInt(hex.slice(3, 5), 16) / 255, parseInt(hex.slice(5, 7), 16) / 255, alpha];
  }
  const parts = hex.match(/[\d.]+/g)?.map(Number) ?? [255, 255, 255];
  return [(parts[0] ?? 255) / 255, (parts[1] ?? 255) / 255, (parts[2] ?? 255) / 255, alpha];
}

const scale = (c: Vec4, k: number, a: number): Vec4 => [c[0] * k, c[1] * k, c[2] * k, a];

const mix = (a: Vec4, b: Vec4, t: number): Vec4 =>
  [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t,
    a[2] + (b[2] - a[2]) * t, a[3] + (b[3] - a[3]) * t];
const black = (color: Vec4): Vec4 => scale(color, 0.035, 1);

function lookUniform(style: OrbitStyle, palette: OrbitPalette): LookUniform {
  const accent = rgb(palette.accent), info = rgb(palette.info), warning = rgb(palette.warning);
  const paper = rgb(palette.paper), ink = rgb(palette.ink), text = rgb(palette.text);
  if (style === ORBIT_FAMILY.relay) {
    return { inner: scale(accent, 0.18, 0.35), outer: scale(accent, 0.05, 0.2), base: text,
      emberA: scale(accent, 0.4, 0.3), emberB: scale(accent, 0.1, 0.1), lift: accent,
      paper: black(accent), ink: accent, warm: accent, crt: 0.9, sky: text,
      mode: 1, bloom: 0.12, pixel: 0 };
  }
  if (style === ORBIT_FAMILY.terminal) {
    return { inner: mix(paper, ink, 0.2), outer: mix(paper, ink, 0.09), base: ink,
      emberA: mix(paper, ink, 0.55), emberB: mix(paper, ink, 0.3), lift: ink,
      paper, ink, warm: ink, crt: 0.25, sky: paper, mode: 2, bloom: 0.08, pixel: 0 };
  }
  if (style === ORBIT_FAMILY.night) {
    return { inner: accent, outer: scale(accent, 0.55, 0.7), base: text, emberA: scale(accent, 0.9, 0.35),
      emberB: scale(accent, 0.7, 0.18), lift: accent, paper: black(accent), ink: accent, warm: scale(accent, 0.35, 1),
      crt: 0.12, sky: scale(accent, 0.16, 1), mode: 3, bloom: 0.45, pixel: 0 };
  }
  if (style === ORBIT_FAMILY.lens) {
    return { inner: accent, outer: scale(accent, 0.5, 0.6), base: text, emberA: scale(accent, 0.9, 0.32),
      emberB: scale(accent, 0.6, 0.18), lift: accent, paper: black(accent), ink: accent, warm: scale(text, 0.3, 1),
      crt: 0.04, sky: scale(accent, 0.2, 1), mode: 4, bloom: 0.5, pixel: 0 };
  }
  if (style === ORBIT_FAMILY.sky) {
    return { inner: info, outer: scale(warning, 0.55, 1), base: text, emberA: scale(warning, 0.9, 0.7),
      emberB: scale(info, 0.7, 0.35), lift: warning, paper: text, ink: info, warm: scale(warning, 0.5, 1),
      crt: 0, sky: scale(info, 0.55, 0.2), mode: 5, bloom: 0.25, pixel: 0 };
  }
  if (style === ORBIT_FAMILY.horizon) {
    return { inner: warning, outer: scale(warning, 0.5, 0.6), base: text, emberA: scale(warning, 0.9, 0.5),
      emberB: scale(warning, 0.6, 0.2), lift: warning, paper, ink: info,
      warm: scale(warning, 0.62, 1), crt: 0, sky: scale(info, 0.3, 0.2), mode: 6, bloom: 0.2, pixel: 0 };
  }
  return { inner: accent, outer: scale(accent, 0.5, 0.7), base: text, emberA: scale(accent, 0.9, 0.5),
    emberB: scale(accent, 0.7, 0.25), lift: accent, paper, ink: accent,
    warm: scale(accent, 0.4, 1), crt: 0, sky: scale(info, 0.22, 1), mode: 7, bloom: 0.12, pixel: 1 };
}

/**
 * The highest device-pixel ratio the scene renders at. Threshold's 1-bit dot grid is drawn per
 * device pixel; capped below the screen's ratio it would be scaled up by the browser and blur,
 * so it alone renders at up to 2x.
 */
export function maxOrbitDpr(style: OrbitStyle): number {
  return style === ORBIT_FAMILY.terminal ? 2 : 1.6;
}

interface Light {
  node: OrbitNode;
  orbit: Vec4;
  label: HTMLDivElement;
}

/** Head position of one light at a time, in the example's scene units (z ≈ 3.2). */
function head(orbit: Vec4, time: number): [number, number, number] {
  const angle = time * orbit[1] + orbit[3];
  const lx = Math.cos(angle) * orbit[0], ly = Math.sin(angle) * orbit[0] * 0.62;
  const c = Math.cos(orbit[2]), s = Math.sin(orbit[2]);
  return [lx * c - ly * s, lx * s + ly * c, 3.2 + Math.sin(angle) * 0.28];
}

const toPx = (p: readonly [number, number, number]): [number, number] =>
  [p[0] * (FOCAL_PX / Math.max(p[2], 0.01)), p[1] * (FOCAL_PX / Math.max(p[2], 0.01))];

export interface GpuOrbitOptions {
  style: OrbitStyle;
  palette: OrbitPalette;
  reducedMotion: boolean;
  text: OrbitText;
  /** Called once if WebGPU cannot start, so the caller can swap in the WebGL view. */
  onFailure(error: unknown): void;
}

export function createGpuOrbit(canvas: HTMLCanvasElement, host: HTMLElement, options: GpuOrbitOptions): OrbitScene {
  let disposed = false;
  let style = options.style, palette = options.palette;
  let look = lookUniform(style, palette);
  const { text } = options;
  // The cap follows the current style: a switch to or from Threshold changes it (`setStyle`).
  let maxDpr = maxOrbitDpr(style);
  let gpu: Gpu | undefined;
  let canvasSurface: Surface | undefined;
  let effects: ReturnType<typeof createEffects> | undefined;
  let targets: ReturnType<typeof createTargets> | undefined;
  let radiance: Radiance | undefined;
  let dust: Dust | undefined;
  let dustBuffer: { dispose(): void } | undefined;
  let scene: Bundle | undefined;
  let observer: ResizeObserver | undefined;
  let time = 0;
  let pointer: [number, number] = [0, 0];
  let pointerTarget: [number, number] = [0, 0];

  const labelLayer = document.createElement("div");
  labelLayer.className = "orbit-labels";
  host.appendChild(labelLayer);
  const tip = document.createElement("div");
  tip.className = "orbit-tip";
  tip.hidden = true;
  host.appendChild(tip);
  const coreLabel = document.createElement("div");
  coreLabel.className = "orbit-label orbit-label-you";
  labelLayer.appendChild(coreLabel);
  const gateLabels: HTMLDivElement[] = [];

  let lights: Light[] = [];
  const sparks: Vec4[] = Array.from({ length: MAX_SPARKS }, () => [0, -1, 1, -1]);
  let nextSpark = 0;
  let model: OrbitModel | null = null;

  const uniform = (): LightsUniform => {
    const relayColour = rgb(palette.relay);
    const core = rgb(palette.core);
    const coreSize = style === ORBIT_FAMILY.sky ? 0.075
      : style === ORBIT_FAMILY.night ? 0.11
        : style === ORBIT_FAMILY.lens ? 0.065
          : style === ORBIT_FAMILY.relay ? 0.05
            : style === ORBIT_FAMILY.horizon || style === ORBIT_FAMILY.terminal || style === ORBIT_FAMILY.pixel ? 0 : 0.05;
    return {
      count: lights.length,
      crt: look.mode,
      pad: [0, 0],
      ember: scale(core, 1.4, coreSize),
      relay: relayColour,
      orbit: Array.from({ length: MAX_LIGHTS }, (_, i) => lights[i]?.orbit ?? [0, 0, 0, 0]),
      color: Array.from({ length: MAX_LIGHTS }, (_, i) => {
        const node = lights[i]?.node;
        if (node === undefined) return [0, 0, 0, 0];
        if (node.path === "offline") return rgb(palette.muted, 0.3);
        if (node.kind === "server" || node.path === "relay") return rgb(palette.muted);
        return rgb(node.kind === "device" ? palette.text : palette.accent);
      }),
      sparks: sparks.map((spark) => [...spark] as Vec4),
      gates: GATES.map((gate, i) => [gate[0], gate[1], gate[2], (model?.relays.length ?? 0) > i ? 1 : 0] as Vec4),
    };
  };
  const push = () => {
    if (disposed || effects === undefined) return;
    const value = uniform();
    setLights(effects, value);
    if (radiance !== undefined) setRadianceLights(radiance, value);
  };

  const setModel = (next: OrbitModel) => {
    if (disposed) return;
    model = next;
    coreLabel.textContent = next.youLabel;
    for (const light of lights) light.label.remove();
    const chosen = [...next.nodes].sort((a, b) => Number(a.path === "offline") - Number(b.path === "offline")).slice(0, MAX_LIGHTS);
    lights = chosen.map((node) => {
      // Spread across the frame: the inner orbit clears the core, the outer one stays inside the panel.
      const radius = node.path === "offline" ? 1.9 : 0.62 + ((node.radius - 1.6) / 2.6) * 1.15;
      const label = document.createElement("div");
      label.className = `orbit-label${node.path === "offline" ? " orbit-label-dim" : ""}`;
      label.tabIndex = 0;
      const name = document.createElement("span");
      name.textContent = truncateOrbitLabel(node.label);
      label.append(name);
      labelLayer.appendChild(label);
      return { node, label, orbit: [radius, node.path === "offline" ? 0.03 : 0.28 / Math.pow(radius, 1.5), node.tilt, node.phase * Math.PI * 2] as Vec4 };
    });
    for (const label of gateLabels) label.remove();
    gateLabels.length = 0;
    next.relays.slice(0, GATES.length).forEach((relay) => {
      const label = document.createElement("div");
      label.className = "orbit-label orbit-label-gate";
      label.tabIndex = 0;
      const glyph = document.createElement("span");
      glyph.className = "orbit-label-glyph";
      glyph.textContent = "◇";
      const name = document.createElement("span");
      name.textContent = truncateOrbitLabel(relay.id.replace(/^relay:/u, ""));
      label.append(glyph, name);
      labelLayer.appendChild(label);
      gateLabels.push(label);
    });
    push();
  };

  const packet = (nodeId: string, direction: "in" | "out") => {
    if (disposed || options.reducedMotion) return;
    const index = lights.findIndex((light) => light.node.id === nodeId);
    if (index < 0 || lights[index]!.node.path === "offline") return;
    const node = lights[index]!.node;
    const gate = node.relay === null ? -1 : Math.max(0, model?.relays.findIndex((relay) => relay.id === node.relay) ?? 0);
    sparks[nextSpark] = [index, time, direction === "out" ? 1 : -1, gate];
    nextSpark = (nextSpark + 1) % MAX_SPARKS;
    push();
  };

  const screen = (p: readonly [number, number, number], width: number, height: number, lift = 0) => {
    const px = toPx(p);
    const aspect = width / height;
    const x = (px[0] / (HALF_HEIGHT_PX * aspect) + 1) / 2 * width;
    const y = (1 - (px[1] + lift) / HALF_HEIGHT_PX) / 2 * height;
    return [x, y] as const;
  };
  const place = (element: HTMLElement, p: readonly [number, number, number], width: number, height: number, lift = 0) => {
    const [x, y] = screen(p, width, height, lift);
    element.style.transform = `translate(${x}px, ${y}px) translate(-50%, 10px)`;
    return [x, y] as const;
  };

  const priorityOf = (node: OrbitNode): number =>
    node.kind === "person" ? 1 : node.kind === "device" ? 2 : node.kind === "server" ? 3 : 5;
  const clearRevealed = () => {
    for (const light of lights) delete light.label.dataset.revealed;
    for (const label of gateLabels) delete label.dataset.revealed;
  };

  const onMove = (event: PointerEvent) => {
    const rect = canvas.getBoundingClientRect();
    pointerTarget = [((event.clientX - rect.left) / Math.max(1, rect.width)) * 2 - 1, ((event.clientY - rect.top) / Math.max(1, rect.height)) * 2 - 1];
    const x = event.clientX - rect.left, y = event.clientY - rect.top;
    clearRevealed();
    const near = (p: readonly [number, number, number], r: number) => {
      const px = toPx(p), aspect = rect.width / rect.height;
      const sx = (px[0] / (HALF_HEIGHT_PX * aspect) + 1) / 2 * rect.width, sy = (1 - px[1] / HALF_HEIGHT_PX) / 2 * rect.height;
      return Math.hypot(sx - x, sy - y) < r;
    };
    coreLabel.classList.toggle("orbit-label-shown", near([0, 0, 3.2], 60));
    let found: string | null = null;
    for (const light of lights) {
      const lightHead = head(light.orbit, time);
      if (near(lightHead, 30)) light.label.dataset.revealed = "true";
      if (!near(lightHead, 16)) continue;
      const node = light.node;
      const host = node.relay === null ? null : model?.relays.find((relay) => relay.id === node.relay)?.host ?? node.relay;
      const route = node.path === "offline" ? text.offline
        : host !== null ? text.relayVia(host)
          : node.direct === "direct_lan" ? text.directLan
            : node.direct === "direct_internet" ? text.directInternet : text.direct;
      found = `${node.label}\n${node.context === null ? "" : `${node.context} · `}${route}${node.rttMs === null ? "" : ` · ${text.rtt(node.rttMs)}`}${node.connectedSinceMs === null ? "" : ` · ${text.since(node.connectedSinceMs)}`}`;
      light.label.dataset.revealed = "true";
      break;
    }
    if (found === null) model?.relays.slice(0, GATES.length).forEach((relay, i) => {
      const label = gateLabels[i];
      if (label && near(GATES[i]!, 30)) label.dataset.revealed = "true";
      if (found === null && near(GATES[i]!, 18)) {
        found = text.gate(relay.host);
        if (label) label.dataset.revealed = "true";
      }
    });
    if (found !== null) {
      tip.textContent = found;
      tip.hidden = false;
      tip.style.left = `${Math.min(rect.width - 220, x + 14)}px`;
      tip.style.top = `${Math.min(rect.height - 60, y + 14)}px`;
    } else tip.hidden = true;
  };
  const onLeave = () => {
    pointerTarget = [0, 0]; tip.hidden = true; coreLabel.classList.remove("orbit-label-shown");
    clearRevealed();
  };
  canvas.addEventListener("pointermove", onMove);
  canvas.addEventListener("pointerleave", onLeave);

  let resizeFrame = 0;
  const applyResize = () => {
    resizeFrame = 0;
    if (disposed || gpu === undefined || effects === undefined || targets === undefined || radiance === undefined) return;
    const rect = canvas.getBoundingClientRect();
    const dpr = Math.min(maxDpr, Math.max(1, window.devicePixelRatio || 1));
    const pixels: [number, number] = [Math.max(1, Math.round(rect.width * dpr)), Math.max(1, Math.round(rect.height * dpr))];
    const previousTargets = targets, previousRadiance = radiance;
    targets = createTargets(gpu, pixels);
    radiance = createRadiance(gpu, pixels);
    setBindings(effects, targets, radiance);
    dust?.setLightField(radiance.irradiance.color.view);
    void prewarmRadiance(radiance).catch(() => {});
    destroyTargets(previousTargets);
    destroyRadiance(previousRadiance);
    push();
  };
  const measure = () => { if (resizeFrame === 0) resizeFrame = requestAnimationFrame(applyResize); };

  const destroy = () => {
    if (disposed) return;
    disposed = true;
    if (resizeFrame !== 0) cancelAnimationFrame(resizeFrame);
    observer?.disconnect();
    canvas.removeEventListener("pointermove", onMove);
    canvas.removeEventListener("pointerleave", onLeave);
    gpu?.dispose();
    dustBuffer?.dispose();
    dust?.destroy();
    labelLayer.remove();
    tip.remove();
  };

  const initialize = async () => {
    const start = performance.now();
    if (navigator.gpu === undefined) throw new Error("WebGPU unavailable");
    const { init } = await import("vgpu");
    if (disposed) return;
    const nextGpu = await init({ requiredLimits: { maxStorageBuffersInVertexStage: 1 } as never });
    if (disposed) { nextGpu.dispose(); return; }
    gpu = nextGpu;
    canvasSurface = surface(gpu, canvas, { dpr: [1, maxDpr] });
    targets = createTargets(gpu, canvasSurface.size);
    effects = createEffects(gpu, targets);
    radiance = createRadiance(gpu, canvasSurface.size);
    dust = createDust(gpu.gpu as GPUDevice);
    dustBuffer = gpu.device.wrapBuffer(dust.buffer);
    effects.stars.set({ particles: dustBuffer });
    dust.setLightField(radiance.irradiance.color.view);
    setBindings(effects, targets, radiance);
    setLook(effects, look);
    push();
    const compiling = performance.now();
    await Promise.all([prewarm(effects, targets, canvasSurface), prewarmRadiance(radiance)]);
    if (disposed) return;
    const compiled = performance.now();
    let firstFrame = true;
    scene = recordScene(gpu, effects);
    observer = new ResizeObserver(measure);
    observer.observe(canvas);
    const gpuClock = clock(gpu);
    frameLoop(gpu, (frame) => {
      if (disposed || effects === undefined || targets === undefined || radiance === undefined || dust === undefined ||
        canvasSurface === undefined || scene === undefined) return;
      time = options.reducedMotion ? 3 : gpuClock.time;
      const width = canvas.clientWidth, height = canvas.clientHeight;
      const aspect = targets.scene.size[0] / targets.scene.size[1];
      const heads = lights.filter((light) => light.node.path !== "offline").map((light) => toPx(head(light.orbit, time)));
      dust.update(time, options.reducedMotion ? 0 : gpuClock.deltaTime, aspect, heads);
      setTime(effects, radiance, time);
      pointer = [pointer[0] + (pointerTarget[0] - pointer[0]) * 0.06, pointer[1] + (pointerTarget[1] - pointer[1]) * 0.06];
      setPointer(effects, pointer);
      renderChain(frame, effects, targets, canvasSurface, scene, radiance);
      if (firstFrame) {
        firstFrame = false;
        console.info("Device map WebGPU ms", {
          setup: compiling - start, shaders: compiled - compiling, firstFrame: performance.now() - start,
        });
      }
      const placements: OrbitLabelPlacement[] = [];
      for (const light of lights) {
        const [x, y] = screen(head(light.orbit, time), width, height);
        placements.push({ element: light.label, x, y, priority: priorityOf(light.node) });
      }
      model?.relays.slice(0, GATES.length).forEach((_, i) => {
        const label = gateLabels[i];
        if (label) {
          const [x, y] = screen(GATES[i]!, width, height);
          placements.push({ element: label, x, y, priority: 4 });
        }
      });
      placeOrbitLabels(placements, width, height);
      place(coreLabel, [0, 0, 3.2], width, height, 70);
    });
  };
  initialize().catch((error: unknown) => {
    if (disposed) return;
    destroy();
    options.onFailure(error);
  });

  return {
    setModel,
    setStyle(nextStyle, nextPalette) {
      const previousMaxDpr = maxDpr;
      style = nextStyle; palette = nextPalette;
      maxDpr = maxOrbitDpr(style);
      look = lookUniform(style, palette);
      if (effects !== undefined) setLook(effects, look);
      push();
      if (maxDpr !== previousMaxDpr && gpu !== undefined && canvasSurface !== undefined) {
        // The surface fixed its ratio range when it was made: make it again for the new cap,
        // then size the targets to it.
        canvasSurface.dispose();
        canvasSurface = surface(gpu, canvas, { dpr: [1, maxDpr] });
        measure();
      }
    },
    packet,
    destroy,
  };
}
