import {
  bundle,
  draw,
  effect,
  sampler,
  target,
  type Bundle,
  type Frame,
  type Gpu,
  type Surface,
  type Target,
} from "vgpu";

import atmosphereWgsl from "./atmosphere.wgsl";
import {
  encodeRadiance,
  setRadianceScene,
  setRadianceTime,
  type Radiance,
} from "./radiance";
import blurWgsl from "./blur.wgsl";
import brightWgsl from "./bright.wgsl";
import nebulaWgsl from "./nebula.wgsl";
import postWgsl from "./post.wgsl";
import starsWgsl from "./stars.wgsl";
import trailsWgsl from "./trails.wgsl";

type Output = Surface | Target;

const CLEAR = [0, 0, 0, 1] as const;
const SCENE_FORMAT = "rgba16float" as const;
// 8 lights × (191 history segments + 1 head halo), 16 sparks, 2 relay gates.
export const TRAIL_INSTANCES = 8 * 192 + 16 + 2;
// Dense enough for each orbiting light to tint several motes as it passes.
export const DUST_COUNT = 1024;

const BLURS = [
  { direction: [1, 0], radius: 1 },
  { direction: [0, 1], radius: 1 },
  { direction: [1, 0], radius: 2.4 },
  { direction: [0, 1], radius: 2.4 },
] as const;

export function createEffects(gpu: Gpu, targets: Targets) {
  const aspect = targets.scene.size[0] / targets.scene.size[1];
  const samp = sampler(gpu, { minFilter: "linear", magFilter: "linear" });
  const additive = {
    color: { src: "src-alpha", dst: "one" },
    alpha: { src: "one", dst: "one" },
  } as const;
  return {
    nebula: effect(gpu, nebulaWgsl, {
      label: "particle-orbit-nebula",
      set: { params: { time: 0, aspect, size: [...targets.scene.size], inner: [0.157, 0.275, 0.667, 0.2],
        outer: [0.039, 0.078, 0.275, 0.08], paper: [0, 0, 0, 1], ink: [0.75, 0.9, 0.2, 1],
        warm: [0.6, 0.3, 0.1, 1], sky: [0, 0, 0, 0], mode: 0, crt: 0, bloom: 0, pixel: 0 } },
    }),
    stars: draw(gpu, {
      shader: starsWgsl,
      vertices: 6,
      instances: DUST_COUNT,
      blend: additive,
      label: "particle-orbit-stars",
      set: { params: { time: 0, aspect, pad: [0, 0], base: [0.75, 0.83, 1, 1],
        ink: [0.8, 0.9, 0.2, 1], paper: [0, 0, 0, 1], mode: 0, pad2: 0, pad3: 0 } },
    }),
    atmosphere: effect(gpu, atmosphereWgsl, {
      label: "particle-orbit-atmosphere",
      set: { samp, params: { time: 0, aspect, pad: [0, 0], emberA: [0.275, 0.431, 0.941, 0.55],
        emberB: [0.118, 0.235, 0.667, 0.22], lift: [0.25, 0.45, 1, 1],
        paper: [0, 0, 0, 1], ink: [0.75, 0.9, 0.2, 1], mode: 0, pad2: 0, pad3: 0 } },
    }),
    trails: draw(gpu, {
      shader: trailsWgsl,
      vertices: 6,
      instances: TRAIL_INSTANCES,
      blend: additive,
      label: "particle-orbit-trails",
      set: { params: { time: 0, aspect } },
    }),
    bright: effect(gpu, brightWgsl, {
      label: "particle-orbit-bright",
      set: { samp },
    }),
    blur: BLURS.map((options, i) =>
      effect(gpu, blurWgsl, {
        label: `particle-orbit-blur-${i}`,
        set: {
          samp,
          blur: { ...options, texelSize: targets.bloom[i % 2].texelSize },
        },
      })
    ),
    post: effect(gpu, postWgsl, {
      label: "particle-orbit-post",
      set: { samp, params: { pointer: [0, 0], time: 0, aspect, crt: 1, sky: [0, 0, 0, 0],
        paper: [0, 0, 0, 1], ink: [0.75, 0.9, 0.2, 1], inner: [0.2, 0.8, 0.9, 1],
        outer: [0.8, 0.3, 0.8, 1], warm: [0.9, 0.5, 0.2, 1], mode: 0, bloom: 0.55, pixel: 0, pad: 0 } },
    }),
  };
}

export type Effects = ReturnType<typeof createEffects>;

export function createTargets(gpu: Gpu, size: readonly [number, number]) {
  const owned: Target[] = [];
  const own = (created: Target) => {
    owned.push(created);
    return created;
  };
  try {
    const bloomHeight = Math.min(360, size[1]);
    const bloomSize: [number, number] = [
      Math.max(1, Math.round((bloomHeight * size[0]) / size[1])),
      bloomHeight,
    ];
    return {
      // Compatibility mode cannot combine rgba16float with MSAA. Keep HDR and
      // fall back to a single-sampled scene there; core WebGPU retains 4× MSAA.
      scene: own(
        target(gpu, {
          size,
          format: SCENE_FORMAT,
          msaa: !gpu.device.isCompatibilityMode,
        })
      ),
      composite: own(target(gpu, { size, format: SCENE_FORMAT })),
      bloom: [
        own(target(gpu, { size: bloomSize, format: SCENE_FORMAT })),
        own(target(gpu, { size: bloomSize, format: SCENE_FORMAT })),
      ] as const,
    };
  } catch (error) {
    for (const created of owned.reverse()) destroy(created);
    throw error;
  }
}

export type Targets = ReturnType<typeof createTargets>;

export function destroyTargets(targets: Targets): void {
  destroy(targets.bloom[1]);
  destroy(targets.bloom[0]);
  destroy(targets.composite);
  destroy(targets.scene);
}

function destroy(color: Target | undefined): void {
  (color as { destroy?: () => void } | undefined)?.destroy?.();
}

export function setBindings(
  effects: Effects,
  targets: Targets,
  radiance: Radiance
): void {
  const aspect = targets.scene.size[0] / targets.scene.size[1];
  effects.nebula.set({ params: { aspect, size: [...targets.scene.size] } });
  effects.stars.set({ params: { aspect } });
  effects.atmosphere.set({ src: targets.scene, params: { aspect } });
  effects.trails.set({ params: { aspect } });
  effects.bright.set({ src: targets.composite });
  effects.blur.forEach((pass, i) =>
    pass.set({
      src: targets.bloom[i % 2],
      blur: { texelSize: targets.bloom[i % 2].texelSize },
    })
  );
  effects.post.set({
    src: targets.composite,
    bloom: targets.bloom[0],
    radiance: radiance.irradiance,
    params: { aspect },
  });
  setRadianceScene(radiance, targets.scene);
}

export function setTime(
  effects: Effects,
  radiance: Radiance,
  time: number
): void {
  const params = { params: { time } };
  effects.nebula.set(params);
  effects.stars.set(params);
  effects.atmosphere.set(params);
  effects.trails.set(params);
  effects.post.set(params);
  setRadianceTime(radiance, time);
}

export function setPointer(
  effects: Effects,
  pointer: readonly [number, number]
): void {
  effects.post.set({ params: { pointer } });
}

export async function prewarm(
  effects: Effects,
  targets: Targets,
  output: Output
): Promise<void> {
  await Promise.all([
    effects.nebula.compile(targets.scene),
    effects.stars.compile(targets.scene),
    effects.atmosphere.compile(targets.composite),
    effects.trails.compile(targets.composite),
    effects.bright.compile(targets.bloom[0]),
    ...effects.blur.map((pass, i) => pass.compile(targets.bloom[(i + 1) % 2])),
    effects.post.compile({ colors: [output.format] }),
  ]);
}

// Bundles freeze the render signature, not the target, so they survive resizes.
export function recordScene(gpu: Gpu, effects: Effects): Bundle {
  return bundle(
    gpu,
    {
      target: {
        colors: [SCENE_FORMAT],
        sampleCount: gpu.device.isCompatibilityMode ? 1 : 4,
      },
      label: "particle-orbit-scene",
    },
    (pass) => {
      pass.draw(effects.nebula);
      pass.draw(effects.stars);
    }
  );
}

export function renderChain(
  frame: Frame,
  effects: Effects,
  targets: Targets,
  output: Output,
  scene: Bundle,
  radiance: Radiance
): void {
  frame.pass({ target: targets.scene, clear: CLEAR }, (pass) =>
    pass.bundles(scene)
  );
  encodeRadiance(frame, radiance);
  frame.pass({ target: targets.composite, clear: CLEAR }, (pass) => {
    pass.draw(effects.atmosphere);
    pass.draw(effects.trails);
  });
  frame.pass({ target: targets.bloom[0], clear: CLEAR }, (pass) =>
    pass.draw(effects.bright)
  );
  effects.blur.forEach((pass, i) => {
    frame.pass(
      { target: targets.bloom[(i + 1) % 2], clear: CLEAR },
      (framePass) => framePass.draw(pass)
    );
  });
  frame.pass({ target: output, clear: CLEAR }, (pass) =>
    pass.draw(effects.post)
  );
}

/** Everything the lights, sparks and gates draw from; shared by trails.wgsl and rc-emitter.wgsl. */
export interface LightsUniform {
  count: number;
  crt: number;
  pad: [number, number];
  ember: [number, number, number, number];
  relay: [number, number, number, number];
  orbit: [number, number, number, number][];
  color: [number, number, number, number][];
  sparks: [number, number, number, number][];
  gates: [number, number, number, number][];
}

/** A look's colours and finish for the backdrop passes. */
export interface LookUniform {
  inner: [number, number, number, number];
  outer: [number, number, number, number];
  base: [number, number, number, number];
  emberA: [number, number, number, number];
  emberB: [number, number, number, number];
  lift: [number, number, number, number];
  paper: [number, number, number, number];
  ink: [number, number, number, number];
  warm: [number, number, number, number];
  crt: number;
  sky: [number, number, number, number];
  mode: number;
  bloom: number;
  pixel: number;
}

export function setLights(effects: Effects, lights: LightsUniform): void {
  effects.trails.set({ lights });
}

export function setLook(effects: Effects, look: LookUniform): void {
  effects.nebula.set({ params: { inner: look.inner, outer: look.outer, paper: look.paper, ink: look.ink,
    warm: look.warm, sky: look.sky, mode: look.mode, crt: look.crt, bloom: look.bloom, pixel: look.pixel } });
  effects.stars.set({ params: { base: look.base, ink: look.ink, paper: look.paper, mode: look.mode } });
  effects.atmosphere.set({ params: { emberA: look.emberA, emberB: look.emberB, lift: look.lift,
    paper: look.paper, ink: look.ink, mode: look.mode } });
  effects.post.set({ params: { crt: look.crt, sky: look.sky, paper: look.paper, ink: look.ink,
    inner: look.inner, outer: look.outer, warm: look.warm, mode: look.mode, bloom: look.bloom,
    pixel: look.pixel } });
}
