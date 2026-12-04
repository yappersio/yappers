// The three.js fallback's recognisable galaxy backdrops. They are deliberately simpler than the
// WebGPU passes: rings and a sweep, a dotted globe, nebula/bokeh sprites, a gradient sky with
// cloud sprites, a horizon and its reflection, and chunky pixel stars. Every colour comes from the
// look's palette tokens.

import * as THREE from "three";
import type { OrbitPalette } from "./orbitScene";
import { ORBIT_FAMILY, type OrbitFamily } from "../../../shared/theme/orbitStyle";

export interface GalaxyBackdrop {
  group: THREE.Group;
  update(time: number, reducedMotion: boolean): void;
  setStyle(style: OrbitFamily, palette: OrbitPalette): void;
  destroy(): void;
}

function radialTexture(): THREE.CanvasTexture {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 128;
  const context = canvas.getContext("2d")!;
  const gradient = context.createRadialGradient(64, 64, 0, 64, 64, 64);
  gradient.addColorStop(0, "rgba(255,255,255,1)");
  gradient.addColorStop(0.45, "rgba(255,255,255,0.35)");
  gradient.addColorStop(1, "rgba(255,255,255,0)");
  context.fillStyle = gradient;
  context.fillRect(0, 0, 128, 128);
  const texture = new THREE.CanvasTexture(canvas);
  texture.colorSpace = THREE.SRGBColorSpace;
  return texture;
}

/** A vertical gradient over the middle `GRADIENT_SPAN` of the texture, solid colour above and below. */
function gradientTexture(top: string, bottom: string): THREE.CanvasTexture {
  const canvas = document.createElement("canvas");
  canvas.width = 8;
  canvas.height = 256;
  const context = canvas.getContext("2d")!;
  const gradient = context.createLinearGradient(0, 0, 0, 256);
  const edge = (1 - GRADIENT_SPAN) / 2;
  gradient.addColorStop(0, top);
  gradient.addColorStop(edge, top);
  gradient.addColorStop(1 - edge, bottom);
  gradient.addColorStop(1, bottom);
  context.fillStyle = gradient;
  context.fillRect(0, 0, 8, 256);
  const texture = new THREE.CanvasTexture(canvas);
  texture.colorSpace = THREE.SRGBColorSpace;
  return texture;
}

// The backdrop group sits 3 units behind the system; the globe is added this far forward so it
// lands on the core at the origin.
const BACKDROP_DEPTH = 3;
const GLOBE_RADIUS = 1.15;
// Planes behind the scene, large enough that the tilted camera never sees their edges. A sky keeps
// its gradient over the middle 14 units it always had and holds its end colours beyond.
const PLANE_SIZE = 60;
const GRADIENT_SPAN = 14 / PLANE_SIZE;

/**
 * Threshold's dotted graticule: points on parallels every 20° and meridians every 30°, spaced
 * `pitch` apart along each line, both stopping short of the poles like the WebGPU globe.
 */
export function globeDots(radius: number, pitch: number): Float32Array {
  const points: number[] = [];
  const at = (lat: number, lon: number) => {
    points.push(radius * Math.cos(lat) * Math.sin(lon), radius * Math.sin(lat), radius * Math.cos(lat) * Math.cos(lon));
  };
  const degree = Math.PI / 180;
  for (let lat = -60; lat <= 60; lat += 20) {
    const count = Math.max(8, Math.round((2 * Math.PI * radius * Math.cos(lat * degree)) / pitch));
    for (let i = 0; i < count; i += 1) at(lat * degree, (i / count) * Math.PI * 2);
  }
  const span = 132 * degree;
  const steps = Math.round((span * radius) / pitch);
  for (let lon = 0; lon < 360; lon += 30) {
    for (let i = 0; i <= steps; i += 1) {
      const lat = -span / 2 + (i / steps) * span;
      if (Math.abs(lat / degree) % 20 < 1e-6) continue;
      at(lat, lon * degree);
    }
  }
  return new Float32Array(points);
}

export function createGalaxyBackdrop(style: OrbitFamily, palette: OrbitPalette): GalaxyBackdrop {
  const group = new THREE.Group();
  group.position.z = -3;
  const glow = radialTexture();
  const owned: { dispose(): void }[] = [glow];
  let spins: { object: THREE.Object3D; speed: number }[] = [];
  let drifts: { object: THREE.Object3D; baseX: number; speed: number; phase: number }[] = [];
  let waves: { object: THREE.Object3D; baseX: number; speed: number; phase: number }[] = [];

  function clear() {
    for (const child of [...group.children]) {
      group.remove(child);
      const object = child as THREE.Mesh | THREE.Points | THREE.Sprite;
      object.geometry?.dispose?.();
      const materials = Array.isArray(object.material) ? object.material : [object.material];
      for (const material of materials) material?.dispose?.();
    }
    spins = [];
    drifts = [];
    waves = [];
  }

  function sprite(color: string, size: number, opacity: number): THREE.Sprite {
    const material = new THREE.SpriteMaterial({ map: glow, color, transparent: true, opacity,
      depthWrite: false, blending: THREE.AdditiveBlending });
    owned.push(material);
    const item = new THREE.Sprite(material);
    item.scale.setScalar(size);
    return item;
  }

  function line(points: THREE.Vector3[], color: string, opacity: number): THREE.Line {
    const geometry = new THREE.BufferGeometry().setFromPoints(points);
    const material = new THREE.LineBasicMaterial({ color, transparent: true, opacity });
    owned.push(geometry, material);
    return new THREE.Line(geometry, material);
  }

  function build(next: OrbitFamily, colors: OrbitPalette) {
    clear();
    const accent = colors.accent, info = colors.info, warning = colors.warning;
    const paper = colors.paper;
    if (next === ORBIT_FAMILY.relay) {
      for (const radius of [1.5, 2.8, 4.1]) {
        const points = Array.from({ length: 129 }, (_, i) => {
          const angle = i / 128 * Math.PI * 2;
          return new THREE.Vector3(Math.cos(angle) * radius, 0, Math.sin(angle) * radius);
        });
        group.add(line(points, colors.text, 0.18));
      }
      const sweep = line([new THREE.Vector3(0, 0, 0), new THREE.Vector3(4.2, 0, 0)], accent, 0.55);
      group.add(sweep);
      spins.push({ object: sweep, speed: 0.7 });
      group.add(line([new THREE.Vector3(-4.2, 0, 0), new THREE.Vector3(4.2, 0, 0)], colors.text, 0.12));
      group.add(line([new THREE.Vector3(0, 0, -4.2), new THREE.Vector3(0, 0, 4.2)], colors.text, 0.12));
    } else if (next === ORBIT_FAMILY.terminal) {
      // Paper behind a dotted globe on the core, in the ink: the same two colours as WebGPU.
      const paperPlane = new THREE.Mesh(new THREE.PlaneGeometry(PLANE_SIZE, PLANE_SIZE),
        new THREE.MeshBasicMaterial({ color: paper }));
      paperPlane.position.set(0, 0, -1);
      group.add(paperPlane);
      owned.push(paperPlane.geometry, paperPlane.material);
      const globe = new THREE.Group();
      globe.position.z = BACKDROP_DEPTH;
      group.add(globe);
      // A paper-coloured sphere just inside the dots hides the far side and whatever orbits behind.
      const occluder = new THREE.Mesh(new THREE.SphereGeometry(GLOBE_RADIUS * 0.97, 32, 24),
        new THREE.MeshBasicMaterial({ color: paper }));
      owned.push(occluder.geometry, occluder.material);
      globe.add(occluder);
      const dotMaterial = new THREE.PointsMaterial({ color: accent, size: 2, sizeAttenuation: false });
      const lines = new THREE.BufferGeometry();
      lines.setAttribute("position", new THREE.BufferAttribute(globeDots(GLOBE_RADIUS, 0.1), 3));
      owned.push(lines, dotMaterial);
      const graticule = new THREE.Points(lines, dotMaterial);
      globe.add(graticule);
      spins.push({ object: graticule, speed: -0.06 });
      // The rim faces the camera, so the globe keeps its outline from any angle.
      const rimCount = Math.round((2 * Math.PI * GLOBE_RADIUS) / 0.09);
      const rim = new THREE.BufferGeometry().setFromPoints(Array.from({ length: rimCount }, (_, i) =>
        new THREE.Vector3(Math.cos(i / rimCount * Math.PI * 2) * GLOBE_RADIUS, Math.sin(i / rimCount * Math.PI * 2) * GLOBE_RADIUS, 0)));
      owned.push(rim);
      const outline = new THREE.Points(rim, dotMaterial);
      outline.lookAt(new THREE.Vector3(0, 4.4, 10.5 + BACKDROP_DEPTH));
      globe.add(outline);
    } else if (next === ORBIT_FAMILY.night) {
      [[-2.2, 1.1, 3.8, accent, 0.25], [1.8, -1.2, 4.6, info, 0.22], [0.4, 1.9, 3.4, warning, 0.18]]
        .forEach(([x, y, size, color, opacity]) => {
          const nebula = sprite(color as string, size as number, opacity as number);
          nebula.position.set(x as number, y as number, 0);
          group.add(nebula);
        });
      for (let index = 0; index < 45; index += 1) {
        const star = sprite(info, 0.08 + Math.random() * 0.16, 0.35);
        star.position.set((Math.random() - 0.5) * 10, (Math.random() - 0.5) * 6, (Math.random() - 0.5) * 3);
        group.add(star);
      }
    } else if (next === ORBIT_FAMILY.lens) {
      for (let index = 0; index < 6; index += 1) {
        const disc = sprite(index % 2 === 0 ? accent : info, 0.9 + Math.random() * 1.4, 0.08);
        disc.position.set((Math.random() - 0.5) * 9, (Math.random() - 0.5) * 5, (Math.random() - 0.5) * 2);
        group.add(disc);
      }
      const ring = line(Array.from({ length: 97 }, (_, i) => {
        const angle = i / 96 * Math.PI * 2;
        return new THREE.Vector3(Math.cos(angle) * 1.25, Math.sin(angle) * 1.25, 0);
      }), info, 0.28);
      group.add(ring);
    } else if (next === ORBIT_FAMILY.sky) {
      const texture = gradientTexture(info, warning);
      owned.push(texture);
      const plane = new THREE.Mesh(new THREE.PlaneGeometry(PLANE_SIZE, PLANE_SIZE), new THREE.MeshBasicMaterial({ map: texture }));
      plane.position.set(0, 0, -1);
      group.add(plane);
      for (let index = 0; index < 8; index += 1) {
        const cloud = sprite(paper, 1.8 + Math.random() * 1.8, 0.08);
        cloud.position.set((Math.random() - 0.5) * 10, (Math.random() - 0.2) * 5, -0.5);
        group.add(cloud);
        drifts.push({ object: cloud, baseX: cloud.position.x, speed: 0.05 + Math.random() * 0.05,
          phase: Math.random() * Math.PI * 2 });
      }
      const sun = sprite(warning, 2.4, 0.85);
      sun.position.set(0, -1.2, 0.4);
      group.add(sun);
    } else if (next === ORBIT_FAMILY.horizon) {
      const texture = gradientTexture(paper, warning);
      owned.push(texture);
      const plane = new THREE.Mesh(new THREE.PlaneGeometry(PLANE_SIZE, PLANE_SIZE), new THREE.MeshBasicMaterial({ map: texture }));
      plane.position.set(0, 0, -1);
      group.add(plane);
      // Water from the horizon line (y -0.7) down past the bottom of the frame.
      const water = new THREE.Mesh(new THREE.PlaneGeometry(PLANE_SIZE, PLANE_SIZE / 2),
        new THREE.MeshBasicMaterial({ color: paper }));
      water.position.set(0, -0.7 - PLANE_SIZE / 4, -0.95);
      group.add(water);
      owned.push(water.geometry, water.material);
      group.add(line([new THREE.Vector3(-10, -0.7, 0), new THREE.Vector3(10, -0.7, 0)], warning, 0.35));
      const sun = sprite(warning, 0.8, 0.7);
      sun.position.set(0, -0.7, 0.4);
      group.add(sun);
      for (let index = 0; index < 9; index += 1) {
        const wave = line([new THREE.Vector3(-5, -1 - index * 0.25, 0), new THREE.Vector3(5, -1 - index * 0.25, 0)],
          warning, 0.1 - index * 0.007);
        group.add(wave);
        waves.push({ object: wave, baseX: 0, speed: 0.4 + index * 0.04, phase: index * 0.7 });
      }
      const reflection = sprite(warning, 0.5, 0.3);
      reflection.position.set(0, -1.5, 0.5);
      reflection.scale.set(0.5, 2.0, 1);
      group.add(reflection);
    } else if (next === ORBIT_FAMILY.pixel) {
      for (let index = 0; index < 35; index += 1) {
        const star = new THREE.Mesh(new THREE.PlaneGeometry(0.08, 0.08),
          new THREE.MeshBasicMaterial({ color: index % 5 === 0 ? warning : index % 3 === 0 ? info : accent }));
        star.position.set((Math.random() - 0.5) * 10, (Math.random() - 0.5) * 6, (Math.random() - 0.5) * 2);
        group.add(star);
      }
      const sun = new THREE.Mesh(new THREE.PlaneGeometry(0.7, 0.7),
        new THREE.MeshBasicMaterial({ color: warning }));
      sun.position.set(0, 0, 0.3);
      group.add(sun);
    }
    group.visible = true;
  }

  build(style, palette);
  return {
    group,
    update(time, reduced) {
      const t = reduced ? 0 : time;
      for (const spin of spins) spin.object.rotation.y = -t * spin.speed;
      for (const drift of drifts) {
        drift.object.position.x = drift.baseX + Math.sin(t * drift.speed + drift.phase) * 0.5;
      }
      for (const wave of waves) {
        wave.object.position.x = wave.baseX + Math.sin(t * wave.speed + wave.phase) * 0.18;
      }
    },
    setStyle(next, colors) {
      build(next, colors);
    },
    destroy() {
      clear();
      for (const item of owned) item.dispose();
      glow.dispose();
    },
  };
}
