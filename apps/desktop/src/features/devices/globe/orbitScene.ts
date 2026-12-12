// The Devices orbit view, drawn with three.js. This device is the glowing core; each connected
// person or device is a light on its own tilted orbit leaving a fading trail; dust drifts round
// the core and leans toward the lights; packets fly as sparks between the core and a light,
// through a relay's gate when the link is relayed. Three styles give each look its own structure:
//   wire  (Relay, Terminal): wireframe core, dashed orbit rings, square sparks, hard edges;
//   neon  (Night, Lens):     a nebula core, no rings, long colour-shifting trails, bright dust;
//   soft  (Sky, Horizon, Pixel): a warm sun, pastel rings, soft round lights, slow drift.
// Everything is disposed in destroy(); the loop is capped at 30 fps and stops while hidden.

import * as THREE from "three";
import { ORBIT_OUTER, type OrbitModel, type OrbitNode, type OrbitRelay } from "./globeModel";

import { ORBIT_FAMILY, orbitMotion, type OrbitFamily as GalaxyFamily } from "../../../shared/theme/orbitStyle";
import { createGalaxyBackdrop } from "./galaxyBackdrop";
import { placeOrbitLabels, truncateOrbitLabel, type OrbitLabelPlacement } from "./orbitLabels";
export type OrbitStyle = GalaxyFamily;

type DrawingFamily = "wire" | "neon" | "soft";
function family(style: OrbitStyle): DrawingFamily {
  if (style === ORBIT_FAMILY.relay || style === ORBIT_FAMILY.terminal) return "wire";
  if (style === ORBIT_FAMILY.night || style === ORBIT_FAMILY.lens) return "neon";
  return "soft";
}

export interface OrbitPalette {
  accent: string;
  relay: string;
  device: string;
  text: string;
  muted: string;
  core: string;
  /** Threshold's paper and ink; other looks use them only as neutral shades. */
  paper: string;
  ink: string;
  info: string;
  warning: string;
  /** The theme's text colour for dark artwork; the map uses it over its own backdrop. */
  onArt: string;
}

export interface OrbitText {
  you: string;
  relayVia(host: string): string;
  direct: string;
  directLan: string;
  directInternet: string;
  offline: string;
  rtt(ms: number): string;
  gate(host: string): string;
  since(ms: number): string;
}

export interface OrbitSceneOptions {
  style: OrbitStyle;
  palette: OrbitPalette;
  reducedMotion: boolean;
  text: OrbitText;
}

export interface OrbitScene {
  setModel(model: OrbitModel): void;
  setStyle(style: OrbitStyle, palette: OrbitPalette): void;
  /** One packet between this device and a node: "out" leaves the core, "in" arrives at it. */
  packet(nodeId: string, direction: "in" | "out"): void;
  destroy(): void;
}

const GATE_RADIUS = ORBIT_OUTER + 1.3;
const TRAIL = 48;
const DUST = 1600;
/** The same ring the WebGPU path draws: at most this many sparks in flight. */
const MAX_SPARKS = 16;

function glowTexture(): THREE.CanvasTexture {
  const size = 128;
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = size;
  const context = canvas.getContext("2d")!;
  const gradient = context.createRadialGradient(size / 2, size / 2, 0, size / 2, size / 2, size / 2);
  gradient.addColorStop(0, "rgba(255,255,255,1)");
  gradient.addColorStop(0.25, "rgba(255,255,255,0.55)");
  gradient.addColorStop(1, "rgba(255,255,255,0)");
  context.fillStyle = gradient;
  context.fillRect(0, 0, size, size);
  const texture = new THREE.CanvasTexture(canvas);
  texture.colorSpace = THREE.SRGBColorSpace;
  return texture;
}

interface Orbiter {
  node: OrbitNode;
  plane: THREE.Quaternion;
  head: THREE.Sprite;
  ring: THREE.Line | null;
  trail: THREE.Line;
  history: THREE.Vector3[];
  angle: number;
  speed: number;
  label: HTMLDivElement;
}

interface Spark {
  sprite: THREE.Sprite;
  from: () => THREE.Vector3;
  via: (() => THREE.Vector3) | null;
  to: () => THREE.Vector3;
  t: number;
  speed: number;
}

export function createOrbitScene(canvas: HTMLCanvasElement, host: HTMLElement, options: OrbitSceneOptions): OrbitScene {
  let { style, palette } = options;
  const { reducedMotion, text } = options;
  const renderer = new THREE.WebGLRenderer({ canvas, antialias: true, alpha: true, powerPreference: "low-power" });
  renderer.setPixelRatio(Math.min(window.devicePixelRatio, 1.75));
  const scene = new THREE.Scene();
  const camera = new THREE.PerspectiveCamera(42, 1, 0.1, 100);
  const system = new THREE.Group();
  scene.add(system);
  const backdrop = createGalaxyBackdrop(style, palette);
  scene.add(backdrop.group);
  const glow = glowTexture();
  const disposables: { dispose(): void }[] = [glow];
  const track = <T extends { dispose(): void }>(item: T): T => { disposables.push(item); return item; };

  const labelLayer = document.createElement("div");
  labelLayer.className = "orbit-labels";
  host.appendChild(labelLayer);
  const tip = document.createElement("div");
  tip.className = "orbit-tip";
  tip.hidden = true;
  host.appendChild(tip);

  // ---- core ----
  const coreGlow = new THREE.Sprite(track(new THREE.SpriteMaterial({ map: glow, transparent: true, depthWrite: false,
    blending: THREE.AdditiveBlending })));
  const coreWire = new THREE.LineSegments(track(new THREE.WireframeGeometry(track(new THREE.IcosahedronGeometry(0.42, 1)))),
    track(new THREE.LineBasicMaterial({ transparent: true })));
  const coreBody = new THREE.Mesh(track(new THREE.SphereGeometry(0.2, 24, 16)), track(new THREE.MeshBasicMaterial()));
  system.add(coreGlow, coreWire, coreBody);

  // ---- dust: drifts round the core and leans toward the nearest light ----
  const dustPositions = new Float32Array(DUST * 3);
  const dustState: { r: number; a: number; y: number; w: number }[] = [];
  for (let index = 0; index < DUST; index += 1) {
    const r = 0.6 + Math.pow(Math.random(), 0.7) * (ORBIT_OUTER + 0.8);
    dustState.push({ r, a: Math.random() * Math.PI * 2, y: (Math.random() - 0.5) * 0.9 * (r / ORBIT_OUTER), w: 0.15 / Math.pow(r, 1.2) });
  }
  const dustGeometry = track(new THREE.BufferGeometry());
  dustGeometry.setAttribute("position", new THREE.BufferAttribute(dustPositions, 3));
  const dustMaterial = track(new THREE.PointsMaterial({ map: glow, transparent: true, depthWrite: false,
    blending: THREE.AdditiveBlending, sizeAttenuation: true }));
  const dust = new THREE.Points(dustGeometry, dustMaterial);
  system.add(dust);

  // ---- gates (relays) on the outer ring ----
  const gates = new Map<string, { relay: OrbitRelay; mesh: THREE.Object3D; position: THREE.Vector3; label: HTMLDivElement }>();
  const gateGeometry = track(new THREE.OctahedronGeometry(0.16, 0));
  const gateWire = track(new THREE.WireframeGeometry(gateGeometry));
  const gateMaterial = track(new THREE.LineBasicMaterial({ transparent: true }));
  const gateSpriteMaterial = track(new THREE.SpriteMaterial({ map: glow, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending }));
  const outerRing = new THREE.Line(track(new THREE.BufferGeometry().setFromPoints(
    new Array(129).fill(0).map((_, i) => new THREE.Vector3(Math.cos(i / 128 * Math.PI * 2) * GATE_RADIUS, 0, Math.sin(i / 128 * Math.PI * 2) * GATE_RADIUS)))),
  track(new THREE.LineDashedMaterial({ transparent: true, dashSize: 0.12, gapSize: 0.16 })));
  outerRing.computeLineDistances();
  system.add(outerRing);

  const orbiters = new Map<string, Orbiter>();
  const sparks: Spark[] = [];
  const sparkMaterialIn = track(new THREE.SpriteMaterial({ map: glow, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending }));
  const sparkMaterialRelay = track(new THREE.SpriteMaterial({ map: glow, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending }));
  let model: OrbitModel | null = null;

  const coreLabel = document.createElement("div");
  coreLabel.className = "orbit-label orbit-label-you";
  labelLayer.appendChild(coreLabel);

  function colourOf(node: OrbitNode): THREE.Color {
    if (node.path === "offline") return new THREE.Color(palette.muted);
    if (node.kind === "server" || node.path === "relay") return new THREE.Color(palette.relay);
    return new THREE.Color(node.kind === "device" ? palette.device : palette.accent);
  }

  function orbitPoint(orbiter: Orbiter, angle: number, target: THREE.Vector3): THREE.Vector3 {
    target.set(Math.cos(angle) * orbiter.node.radius, 0, Math.sin(angle) * orbiter.node.radius);
    return target.applyQuaternion(orbiter.plane);
  }

  function buildRing(orbiter: Orbiter): THREE.Line {
    const points = new Array(97).fill(0).map((_, i) => orbitPoint(orbiter, i / 96 * Math.PI * 2, new THREE.Vector3()));
    const material = family(style) === "wire"
      ? new THREE.LineDashedMaterial({ transparent: true, dashSize: 0.06, gapSize: 0.08 })
      : new THREE.LineBasicMaterial({ transparent: true });
    const ring = new THREE.Line(new THREE.BufferGeometry().setFromPoints(points), material);
    ring.computeLineDistances();
    return ring;
  }

  function dropOrbiter(orbiter: Orbiter) {
    system.remove(orbiter.head, orbiter.trail);
    orbiter.head.material.dispose();
    orbiter.trail.geometry.dispose();
    (orbiter.trail.material as THREE.Material).dispose();
    if (orbiter.ring) { system.remove(orbiter.ring); orbiter.ring.geometry.dispose(); (orbiter.ring.material as THREE.Material).dispose(); }
    orbiter.label.remove();
  }

  function styleOrbiter(orbiter: Orbiter) {
    const colour = colourOf(orbiter.node);
    orbiter.head.material.color = colour;
    orbiter.head.material.opacity = orbiter.node.path === "offline" ? 0.35 : 1;
    const size = family(style) === "soft" ? 0.42 : family(style) === "neon" ? 0.5 : 0.34;
    orbiter.head.scale.setScalar(orbiter.node.path === "offline" ? size * 0.6 : size);
    if (orbiter.ring) { system.remove(orbiter.ring); orbiter.ring.geometry.dispose(); (orbiter.ring.material as THREE.Material).dispose(); orbiter.ring = null; }
    if (family(style) !== "neon") {
      orbiter.ring = buildRing(orbiter);
      const material = orbiter.ring.material as THREE.LineBasicMaterial;
      material.color = colour;
      material.opacity = family(style) === "wire" ? 0.35 : 0.22;
      system.add(orbiter.ring);
    }
    const colours = orbiter.trail.geometry.getAttribute("color") as THREE.BufferAttribute;
    const shifted = new THREE.Color(palette.core);
    for (let i = 0; i < TRAIL; i += 1) {
      const fade = 1 - i / TRAIL;
      const c = family(style) === "neon" ? colour.clone().lerp(shifted, i / TRAIL) : colour;
      colours.setXYZ(i, c.r * fade, c.g * fade, c.b * fade);
    }
    colours.needsUpdate = true;
    orbiter.label.className = `orbit-label${orbiter.node.path === "offline" ? " orbit-label-dim" : ""}`;
  }

  function setModel(next: OrbitModel) {
    model = next;
    coreLabel.textContent = next.youLabel;
    const seen = new Set<string>();
    for (const node of next.nodes) {
      seen.add(node.id);
      let orbiter = orbiters.get(node.id);
      if (orbiter === undefined) {
        const trailGeometry = new THREE.BufferGeometry();
        trailGeometry.setAttribute("position", new THREE.BufferAttribute(new Float32Array(TRAIL * 3), 3));
        trailGeometry.setAttribute("color", new THREE.BufferAttribute(new Float32Array(TRAIL * 3), 3));
        const trail = new THREE.Line(trailGeometry, new THREE.LineBasicMaterial({ vertexColors: true, transparent: true,
          blending: THREE.AdditiveBlending, depthWrite: false }));
        const head = new THREE.Sprite(new THREE.SpriteMaterial({ map: glow, transparent: true, depthWrite: false,
          blending: THREE.AdditiveBlending }));
        const label = document.createElement("div");
        labelLayer.appendChild(label);
        orbiter = { node, plane: new THREE.Quaternion(), head, ring: null, trail, history: [], angle: node.phase * Math.PI * 2,
          speed: 0, label };
        system.add(trail, head);
        orbiters.set(node.id, orbiter);
      }
      orbiter.node = node;
      orbiter.plane.setFromEuler(new THREE.Euler(node.tilt, node.node, 0, "YXZ"));
      orbiter.speed = node.path === "offline" ? 0.02 : 0.55 / Math.pow(node.radius, 1.5);
      orbiter.label.innerHTML = "";
      const name = document.createElement("span");
      name.textContent = truncateOrbitLabel(node.label);
      orbiter.label.tabIndex = 0;
      orbiter.label.append(name);
      styleOrbiter(orbiter);
    }
    for (const [id, orbiter] of orbiters) if (!seen.has(id)) { dropOrbiter(orbiter); orbiters.delete(id); }
    for (const relay of next.relays) {
      if (gates.has(relay.id)) continue;
      const angle = relay.turn * Math.PI * 2;
      const position = new THREE.Vector3(Math.cos(angle) * GATE_RADIUS, 0, Math.sin(angle) * GATE_RADIUS);
      const group = new THREE.Group();
      group.position.copy(position);
      group.add(new THREE.LineSegments(gateWire, gateMaterial), new THREE.Sprite(gateSpriteMaterial));
      system.add(group);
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
      gates.set(relay.id, { relay, mesh: group, position, label });
    }
  }

  function applyStyle() {
    const core = new THREE.Color(palette.core);
    const accent = new THREE.Color(palette.accent);
    const relay = new THREE.Color(palette.relay);
    coreGlow.material.color = core;
    coreGlow.scale.setScalar(style === ORBIT_FAMILY.pixel ? 1.2
      : style === ORBIT_FAMILY.sky ? 1.6
        : family(style) === "neon" ? 2.6
          : 1.6);
    coreGlow.visible = style !== ORBIT_FAMILY.terminal && style !== ORBIT_FAMILY.horizon;
    coreWire.visible = style === ORBIT_FAMILY.relay;
    (coreWire.material as THREE.LineBasicMaterial).color = accent;
    coreBody.visible = family(style) !== "neon" && style !== ORBIT_FAMILY.terminal && style !== ORBIT_FAMILY.horizon;
    coreBody.material.color = family(style) === "soft" ? core.clone().lerp(new THREE.Color("#ffffff"), 0.5) : accent;
    coreBody.scale.setScalar(family(style) === "soft" ? 1.25 : 1);
    dustMaterial.color = style === ORBIT_FAMILY.relay ? new THREE.Color(palette.text)
      : family(style) === "wire" ? accent : core.clone().lerp(new THREE.Color("#ffffff"), 0.6);
    dustMaterial.size = family(style) === "wire" ? 0.035 : family(style) === "neon" ? 0.07 : 0.06;
    dustMaterial.opacity = family(style) === "soft" ? 0.35 : 0.7;
    // Threshold keeps a quarter of the dust so its dotted globe stays readable, as on WebGPU.
    dustGeometry.setDrawRange(0, Math.ceil(DUST / (style === ORBIT_FAMILY.terminal ? 4 : 2)));
    gateMaterial.color = relay;
    gateSpriteMaterial.color = relay;
    gateSpriteMaterial.opacity = family(style) === "wire" ? 0.35 : 0.8;
    (outerRing.material as THREE.LineDashedMaterial).color = relay;
    (outerRing.material as THREE.LineDashedMaterial).opacity = family(style) === "neon" ? 0.12 : 0.28;
    sparkMaterialIn.color = accent;
    sparkMaterialRelay.color = relay;
    for (const orbiter of orbiters.values()) styleOrbiter(orbiter);
    camera.position.set(0, family(style) === "soft" ? 5.4 : 4.4, family(style) === "soft" ? 11.5 : 10.5);
    camera.lookAt(0, -0.3, 0);
  }

  function packet(nodeId: string, direction: "in" | "out") {
    const orbiter = orbiters.get(nodeId);
    if (orbiter === undefined || orbiter.node.path === "offline" || reducedMotion) return;
    const corePoint = () => new THREE.Vector3();
    const nodePoint = () => orbiter.head.position.clone();
    const gate = orbiter.node.relay === null ? null : gates.get(orbiter.node.relay) ?? null;
    const viaPoint = gate === null ? null : () => gate.position.clone();
    const sprite = new THREE.Sprite(gate === null ? sparkMaterialIn : sparkMaterialRelay);
    sprite.scale.setScalar(family(style) === "wire" ? 0.16 : 0.24);
    system.add(sprite);
    const ms = orbiter.node.rttMs ?? 120;
    sparks.push({ sprite, from: direction === "out" ? corePoint : nodePoint, via: viaPoint,
      to: direction === "out" ? nodePoint : corePoint, t: 0, speed: 1 / (0.7 + Math.min(1500, ms) / 600) });
    if (sparks.length >= MAX_SPARKS) { const old = sparks.shift()!; system.remove(old.sprite); }
  }

  // ---- interaction: drag to turn, hover for detail ----
  let yaw = 0.4, pitch = 0;
  let drag: { x: number; y: number; yaw: number; pitch: number } | null = null;
  const pointer = new THREE.Vector2();
  const raycaster = new THREE.Raycaster();
  const onDown = (event: PointerEvent) => { drag = { x: event.clientX, y: event.clientY, yaw, pitch }; canvas.setPointerCapture(event.pointerId); };
  const onUp = () => { drag = null; };
  const priorityOf = (node: OrbitNode): number =>
    node.kind === "person" ? 1 : node.kind === "device" ? 2 : node.kind === "server" ? 3 : 5;
  const clearRevealed = () => {
    for (const orbiter of orbiters.values()) delete orbiter.label.dataset.revealed;
    for (const gate of gates.values()) delete gate.label.dataset.revealed;
  };
  const onLeave = () => {
    tip.hidden = true; coreLabel.classList.remove("orbit-label-shown"); clearRevealed();
  };
  const onMove = (event: PointerEvent) => {
    const rect = canvas.getBoundingClientRect();
    clearRevealed();
    if (drag !== null) {
      yaw = drag.yaw + (event.clientX - drag.x) * 0.006;
      pitch = Math.max(-0.35, Math.min(0.5, drag.pitch + (event.clientY - drag.y) * 0.004));
    }
    pointer.set(((event.clientX - rect.left) / rect.width) * 2 - 1, -((event.clientY - rect.top) / rect.height) * 2 + 1);
    raycaster.setFromCamera(pointer, camera);
    const localX = event.clientX - rect.left, localY = event.clientY - rect.top;
    const nearScreen = (object: THREE.Object3D, radius: number) => {
      object.getWorldPosition(scratch);
      scratch.project(camera);
      return Math.hypot((scratch.x + 1) / 2 * rect.width - localX, (1 - scratch.y) / 2 * rect.height - localY) < radius;
    };
    const coreHit = raycaster.ray.distanceToPoint(new THREE.Vector3().setFromMatrixPosition(coreBody.matrixWorld)) < 0.7;
    coreLabel.classList.toggle("orbit-label-shown", coreHit);
    let found: string | null = null;
    for (const orbiter of orbiters.values()) {
      if (nearScreen(orbiter.head, 30)) orbiter.label.dataset.revealed = "true";
      if (raycaster.ray.distanceToPoint(orbiter.head.getWorldPosition(new THREE.Vector3())) < 0.35) {
        const node = orbiter.node;
        const route = node.path === "offline" ? text.offline
          : node.path === "relay" && node.relay !== null
            ? text.relayVia(gates.get(node.relay)?.relay.host ?? node.relay)
            : node.direct === "direct_lan" ? text.directLan
              : node.direct === "direct_internet" ? text.directInternet : text.direct;
        found = `${node.label}\n${node.context === null ? "" : `${node.context} · `}${route}${node.rttMs === null ? "" : ` · ${text.rtt(node.rttMs)}`}${node.connectedSinceMs === null ? "" : ` · ${text.since(node.connectedSinceMs)}`}`;
        orbiter.label.dataset.revealed = "true";
        break;
      }
    }
    if (found === null) for (const gate of gates.values()) {
      if (nearScreen(gate.mesh, 30)) gate.label.dataset.revealed = "true";
      if (raycaster.ray.distanceToPoint(gate.mesh.getWorldPosition(new THREE.Vector3())) < 0.4) {
        found = text.gate(gate.relay.host);
        gate.label.dataset.revealed = "true";
        break;
      }
    }
    if (found !== null && drag === null) {
      tip.textContent = found;
      tip.hidden = false;
      tip.style.left = `${Math.min(rect.width - 220, event.clientX - rect.left + 14)}px`;
      tip.style.top = `${Math.min(rect.height - 60, event.clientY - rect.top + 14)}px`;
    } else tip.hidden = true;
  };
  canvas.addEventListener("pointerdown", onDown);
  canvas.addEventListener("pointerup", onUp);
  canvas.addEventListener("pointermove", onMove);
  canvas.addEventListener("pointerleave", onLeave);

  const resize = () => {
    const width = host.clientWidth, height = host.clientHeight;
    if (width === 0 || height === 0) return;
    const pixelated = style === ORBIT_FAMILY.pixel;
    renderer.setPixelRatio(pixelated ? 1 : Math.min(window.devicePixelRatio, 1.75));
    renderer.setSize(pixelated ? Math.max(120, Math.round(width / 3)) : width,
      pixelated ? Math.max(80, Math.round(height / 3)) : height, false);
    canvas.style.width = "100%";
    canvas.style.height = "100%";
    canvas.style.imageRendering = pixelated ? "pixelated" : "";
    camera.aspect = width / height;
    camera.fov = width < 560 ? 60 : 42;
    camera.updateProjectionMatrix();
  };
  const observer = new ResizeObserver(resize);
  observer.observe(host);
  resize();

  // ---- loop ----
  let frameId = 0, last = 0, stopped = false;
  const scratch = new THREE.Vector3();
  const nearest = new THREE.Vector3();
  const started = performance.now();
  let firstFrame = true;
  const frame = (now: number) => {
    if (stopped) return;
    frameId = requestAnimationFrame(frame);
    if (document.hidden || now - last < 33) return;
    const dt = Math.min(0.1, (now - last) / 1000);
    last = now;
    const motion = orbitMotion(reducedMotion);
    backdrop.update(now / 1000, reducedMotion);
    system.rotation.set(0.12 + pitch, yaw + (drag === null ? now * 0.00002 * motion : 0), 0);
    coreWire.rotation.y += dt * 0.3 * motion;
    coreGlow.material.opacity = 0.85 + Math.sin(now * 0.002) * 0.12 * motion;
    for (const orbiter of orbiters.values()) {
      orbiter.angle += dt * orbiter.speed * motion;
      orbitPoint(orbiter, orbiter.angle, orbiter.head.position);
      orbiter.history.unshift(orbiter.head.position.clone());
      if (orbiter.history.length > TRAIL) orbiter.history.pop();
      const trail = orbiter.trail.geometry.getAttribute("position") as THREE.BufferAttribute;
      for (let i = 0; i < TRAIL; i += 1) {
        const point = orbiter.history[Math.min(i, orbiter.history.length - 1)]!;
        trail.setXYZ(i, point.x, point.y, point.z);
      }
      trail.needsUpdate = true;
      orbiter.trail.visible = orbiter.node.path !== "offline" && family(style) !== "soft" || orbiter.node.path !== "offline";
    }
    if (motion) {
      const lights = [...orbiters.values()].filter((o) => o.node.path !== "offline").map((o) => o.head.position);
      for (let i = 0; i < DUST; i += 1) {
        const d = dustState[i]!;
        d.a += d.w * dt * (family(style) === "soft" ? 0.5 : 1);
        scratch.set(Math.cos(d.a) * d.r, d.y, Math.sin(d.a) * d.r);
        if (lights.length > 0 && family(style) !== "soft") {
          let best = Infinity;
          for (const light of lights) { const dist = scratch.distanceToSquared(light); if (dist < best) { best = dist; nearest.copy(light); } }
          if (best < 1.2) scratch.lerp(nearest, (1.2 - best) * 0.25);
        }
        dustPositions[i * 3] = scratch.x; dustPositions[i * 3 + 1] = scratch.y; dustPositions[i * 3 + 2] = scratch.z;
      }
      (dustGeometry.getAttribute("position") as THREE.BufferAttribute).needsUpdate = true;
    }
    for (let i = sparks.length - 1; i >= 0; i -= 1) {
      const spark = sparks[i]!;
      spark.t += dt * spark.speed;
      if (spark.t >= 1) { system.remove(spark.sprite); sparks.splice(i, 1); continue; }
      const a = spark.from(), b = spark.to();
      if (spark.via === null) {
        const mid = a.clone().add(b).multiplyScalar(0.5); mid.y += 0.6;
        new THREE.QuadraticBezierCurve3(a, mid, b).getPoint(spark.t, spark.sprite.position);
      } else {
        const via = spark.via();
        const half = spark.t < 0.5;
        const start = half ? a : via, end = half ? via : b;
        const mid = start.clone().add(end).multiplyScalar(0.5); mid.y += 0.8;
        new THREE.QuadraticBezierCurve3(start, mid, end).getPoint(half ? spark.t * 2 : spark.t * 2 - 1, spark.sprite.position);
      }
    }
    scene.updateMatrixWorld();
    const width = host.clientWidth, height = host.clientHeight;
    const screen = (object: THREE.Object3D, lift = 0) => {
      object.getWorldPosition(scratch);
      scratch.y += lift;
      scratch.project(camera);
      return [((scratch.x + 1) / 2) * width, ((1 - scratch.y) / 2) * height] as const;
    };
    const place = (element: HTMLElement, object: THREE.Object3D, lift = 0) => {
      const [x, y] = screen(object, lift);
      element.style.transform = `translate(${x}px, ${y}px) translate(-50%, 10px)`;
    };
    const placements: OrbitLabelPlacement[] = [];
    for (const orbiter of orbiters.values()) {
      if (orbiter.node.path === "offline") continue;
      const [x, y] = screen(orbiter.head);
      placements.push({ element: orbiter.label, x, y, priority: priorityOf(orbiter.node) });
    }
    for (const orbiter of orbiters.values()) {
      if (orbiter.node.path !== "offline") continue;
      const [x, y] = screen(orbiter.head);
      placements.push({ element: orbiter.label, x, y, priority: priorityOf(orbiter.node) });
    }
    for (const gate of gates.values()) {
      const [x, y] = screen(gate.mesh);
      placements.push({ element: gate.label, x, y, priority: 4 });
    }
    placeOrbitLabels(placements, width, height);
    place(coreLabel, coreBody, 0.45);
    renderer.render(scene, camera);
    if (firstFrame) {
      firstFrame = false;
      console.info("Device map WebGL first frame ms", performance.now() - started);
    }
  };

  applyStyle();
  frameId = requestAnimationFrame(frame);

  return {
    setModel,
    setStyle(nextStyle, nextPalette) {
      style = nextStyle; palette = nextPalette; applyStyle();
      backdrop.setStyle(style, palette);
      resize();
    },
    packet,
    destroy() {
      stopped = true;
      cancelAnimationFrame(frameId);
      backdrop.destroy();
      observer.disconnect();
      canvas.removeEventListener("pointerdown", onDown);
      canvas.removeEventListener("pointerup", onUp);
      canvas.removeEventListener("pointermove", onMove);
      canvas.removeEventListener("pointerleave", onLeave);
      for (const orbiter of orbiters.values()) dropOrbiter(orbiter);
      orbiters.clear();
      for (const spark of sparks) system.remove(spark.sprite);
      sparks.length = 0;
      for (const gate of gates.values()) gate.label.remove();
      gates.clear();
      for (const item of disposables) item.dispose();
      labelLayer.remove();
      tip.remove();
      renderer.dispose();
      void model;
    },
  };
}
