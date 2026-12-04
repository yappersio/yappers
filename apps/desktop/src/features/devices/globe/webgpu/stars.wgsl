// Dust from the TypeGPU simulation buffer vgpu wraps for rendering. This
// struct matches TypeGPU's 48-byte Particle layout.
struct Particle {
  position: vec2f,
  velocity: vec2f,
  seed: f32,
  energy: f32,
  tint: vec3f,
}

struct Params {
  time: f32,
  aspect: f32,
  pad: vec2f,
  base: vec4f,
  ink: vec4f,
  paper: vec4f,
  mode: f32,
  pad2: f32,
  pad3: f32,
}
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> particles: array<Particle>;

const HALF_HEIGHT_PX = 240.0;

struct VertexOut {
  @builtin(position) position: vec4f,
  @location(0) local: vec2f,
  @location(1) alpha: f32,
  @location(2) heat: f32,
  @location(3) tint: vec3f,
}

@vertex fn vs_main(
  @builtin(vertex_index) vertex: u32,
  @builtin(instance_index) instance: u32,
) -> VertexOut {
  var quad = array<vec2f, 6>(
    vec2f(-1.0, -1.0), vec2f(1.0, -1.0), vec2f(-1.0, 1.0),
    vec2f(-1.0, 1.0), vec2f(1.0, -1.0), vec2f(1.0, 1.0),
  );
  let corner = quad[vertex];
  let mote = particles[instance];
  let mode = u32(params.mode + 0.5);
  if (instance % 2u == 1u || (mode == 2u && instance % 4u == 2u)) {
    // Half the dust everywhere; Threshold keeps a quarter so its globe stays readable.
    var hidden: VertexOut;
    hidden.position = vec4f(2.0, 2.0, 2.0, 1.0);
    hidden.local = vec2f(0.0);
    hidden.alpha = 0.0;
    hidden.heat = 0.0;
    hidden.tint = vec3f(0.0);
    return hidden;
  }

  var radius = 0.7 + mote.seed * 1.4 + mote.energy * 2.2;
  if (mode == 4u) { radius *= 2.6; }
  if (mode == 7u) { radius = max(1.0, radius * 0.75); }
  if (mode == 2u) { radius = 1.1; }
  let twinkle = 0.5 + 0.5 * (0.5 + 0.5 * sin(params.time * (0.8 + mote.seed * 2.2) + f32(instance)));

  let px = mote.position + corner * radius;
  var out: VertexOut;
  out.position = vec4f(px.x / (HALF_HEIGHT_PX * params.aspect), px.y / HALF_HEIGHT_PX, 0.0, 1.0);
  out.local = corner;
  out.alpha = twinkle * mix(0.24, 0.62, mote.seed) + mote.energy * 0.5;
  if (mode == 2u) {
    out.alpha = step(0.55, twinkle);
  } else if (mode == 4u) {
    out.alpha = 0.1 + twinkle * 0.12;
  } else if (mode == 5u) {
    out.alpha = 0.2 + twinkle * 0.5;
  } else if (mode == 7u) {
    out.alpha = step(0.3, twinkle) * 0.9;
  }
  out.heat = mote.energy;
  out.tint = mote.tint;
  return out;
}

@fragment fn fs_main(
  @location(0) local: vec2f,
  @location(1) alpha: f32,
  @location(2) heat: f32,
  @location(3) tint: vec3f,
) -> @location(0) vec4f {
  let mode = u32(params.mode + 0.5);
  let falloff = max(0.0, 1.0 - length(local));
  var color = mix(params.base.rgb, vec3f(1.0, 0.98, 0.92), heat);
  color += tint * 1.6;
  if (mode == 1u) {
    // Square neutral dust; lime stays on the device, sweep and live links.
    let square = step(abs(local.x), 0.55) * step(abs(local.y), 0.55);
    return vec4f(params.base.rgb, alpha * square);
  }
  if (mode == 2u) {
    // Coverage for the 1-bit post pass: one square pixel dot, on or off.
    let square = step(abs(local.x), 0.5) * step(abs(local.y), 0.5);
    return vec4f(vec3f(1.0), alpha * square);
  }
  if (mode == 7u) {
    let square = step(abs(local.x), 0.6) * step(abs(local.y), 0.6);
    return vec4f(color, alpha * square);
  }
  if (mode == 4u) {
    return vec4f(color, alpha * smoothstep(1.0, 0.15, length(local)));
  }
  return vec4f(color, alpha * falloff * falloff);
}
