// One procedural backdrop per galaxy: radar, glyph rain, nebula, bokeh, sky, horizon, pixels.
// Every colour arrives from the look's tokens; this pass adds no palette of its own.
struct Params {
  time: f32,
  aspect: f32,
  pad: vec2f,
  inner: vec4f,
  outer: vec4f,
  paper: vec4f,
  ink: vec4f,
  warm: vec4f,
  sky: vec4f,
  mode: f32,
  crt: f32,
  bloom: f32,
  pixel: f32,
}
@group(0) @binding(0) var<uniform> params: Params;

const FRAME = 480.0;
const PI = 3.14159265;

fn pcg(seed: u32) -> u32 {
  var state = seed * 747796405u + 2891336453u;
  let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
  return (word >> 22u) ^ word;
}
fn hash21(p: vec2f) -> f32 {
  return f32(pcg(u32(p.x) ^ pcg(u32(p.y)))) * (1.0 / 4294967295.0);
}
fn noise(p: vec2f) -> f32 {
  let i = floor(p);
  let f = fract(p);
  let u = f * f * (3.0 - 2.0 * f);
  return mix(mix(hash21(i), hash21(i + vec2f(1.0, 0.0)), u.x),
    mix(hash21(i + vec2f(0.0, 1.0)), hash21(i + vec2f(1.0, 1.0)), u.x), u.y);
}
fn fbm(p: vec2f) -> f32 {
  var value = 0.0;
  var scale = 0.5;
  var point = p;
  for (var i = 0u; i < 5u; i++) {
    value += noise(point) * scale;
    point = point * 2.03 + vec2f(17.1, 9.2);
    scale *= 0.5;
  }
  return value;
}
fn shade(color: vec4f, amount: f32) -> vec3f {
  // Shading stays between a colour and its own light/dark ends, never a new hue.
  let light = mix(color.rgb, vec3f(1.0), 0.55);
  let dark = mix(color.rgb, vec3f(0.0), 0.7);
  return select(dark, light, amount > 0.0) * abs(amount) + color.rgb * (1.0 - abs(amount));
}
fn glyph(mask: u32, local: vec2f) -> bool {
  let col = u32(clamp(floor(local.x * 3.0), 0.0, 2.0));
  let row = u32(clamp(floor(local.y * 5.0), 0.0, 4.0));
  return ((mask >> (row * 3u + col)) & 1u) == 1u;
}
fn sun(p: vec2f, centre: vec2f, radius: f32, color: vec3f, strength: f32) -> vec3f {
  let d = length(p - centre);
  let body = 1.0 - smoothstep(radius * 0.82, radius, d);
  let halo = exp(-d * d / max(radius * radius * 14.0, 0.001)) * 0.4;
  return color * (body * strength + halo * strength * 0.55);
}

@fragment fn fs_main(@location(0) uv: vec2f) -> @location(0) vec4f {
  let p = (uv - vec2f(0.5)) * vec2f(params.aspect, 1.0) * FRAME;
  let mode = u32(params.mode + 0.5);
  var color = params.paper.rgb;

  if (mode == 1u) {
    // Relay: tactical radar, black field, range rings, bearing ticks and a sweep.
    let radius = length(p);
    let ring = abs(fract(radius / 72.0) - 0.5);
    let rings = smoothstep(0.055, 0.0, ring) * step(radius, 190.0);
    let cross = smoothstep(0.9, 0.0, min(abs(p.x), abs(p.y))) * step(radius, 210.0);
    let angle = atan2(p.y, p.x);
    let sweep = pow(max(0.0, cos(angle - params.time * 0.8)), 28.0) *
      smoothstep(210.0, 20.0, radius);
    let bearing = step(0.86, fract((angle + PI) / (2.0 * PI) * 48.0)) * step(150.0, radius) * step(radius, 165.0);
    color += params.ink.rgb * (rings * 0.42 + cross * 0.18 + sweep * 0.55 + bearing * 0.3);
    color += params.ink.rgb * exp(-radius * radius / 9000.0) * 0.18;
  } else if (mode == 2u) {
    // Terminal: falling glyph trails in ink on paper, one streak per active column.
    color = params.paper.rgb;
    let cellSize = vec2f(20.0, 24.0);
    let grid = (p + vec2f(240.0, 240.0)) / cellSize;
    let cell = floor(grid);
    let local = fract(grid);
    let columnHash = hash21(vec2f(cell.x + 31.0, 5.0));
    let columnOn = step(0.34, columnHash);
    let head = fract(params.time * (0.045 + columnHash * 0.085) + columnHash * 1.9) * 620.0 - 140.0;
    let y = p.y + 240.0;
    let streak = smoothstep(head - 150.0, head, y) * step(y, head) * columnOn;
    let glyphs = array<u32, 8>(0x7e5u, 0x5c9u, 0x4a5u, 0x72eu, 0x2d5u, 0x6b9u, 0x3c7u, 0x5a5u);
    let chosen = glyphs[u32(hash21(cell + vec2f(0.0, floor(params.time * 2.0))) * 7.999)];
    let lit = glyph(chosen, local);
    let depth = 0.35 + 0.65 * clamp((y - (head - 150.0)) / 150.0, 0.0, 1.0);
    color = mix(color, params.ink.rgb, select(0.0, 1.0, lit) * streak * depth);
    let cursor = step(abs(p.x), 15.0) * step(abs(p.y), 22.0) *
      step(0.5, fract(params.time * 1.4));
    color = mix(color, params.ink.rgb, cursor * 0.9);
  } else if (mode == 3u) {
    // Night: layered deep-space clouds.
    let q = p * 0.006;
    let cloudA = fbm(q + vec2f(params.time * 0.012, -params.time * 0.009));
    let cloudB = fbm(q * 1.7 + vec2f(4.2, 1.8) - params.time * 0.006);
    let cloudC = fbm(q * 0.6 + vec2f(-2.1, 5.3) + params.time * 0.004);
    let mixA = smoothstep(0.25, 0.95, cloudA);
    let mixB = smoothstep(0.35, 0.9, cloudB) * 0.55;
    color = params.sky.rgb;
    color = mix(color, params.inner.rgb, mixA * 0.72);
    color = mix(color, params.outer.rgb, mixB);
    color += params.warm.rgb * pow(cloudC, 3.0) * 0.22;
    color += params.outer.rgb * exp(-dot(p, p) / 26000.0) * 0.5;
  } else if (mode == 4u) {
    // Lens: large out-of-focus discs drifting through the frame.
    color = mix(params.paper.rgb, params.sky.rgb, 0.35);
    let cellSize = 145.0;
    let drift = vec2f(sin(params.time * 0.05), cos(params.time * 0.037)) * 26.0;
    let cell = floor((p + drift) / cellSize);
    let local = fract((p + drift) / cellSize) - 0.5;
    let rnd = hash21(cell);
    let centre = vec2f(hash21(cell + 7.0) - 0.5, hash21(cell + 13.0) - 0.5) * 0.45;
    let disc = 1.0 - smoothstep(0.18, 0.34 + rnd * 0.22, length(local - centre));
    let tint = select(params.outer.rgb, params.inner.rgb, rnd > 0.5);
    color += tint * disc * 0.2 + params.warm.rgb * disc * rnd * 0.08;
    color += params.inner.rgb * exp(-dot(p, p) / 15000.0) * 0.18;
  } else if (mode == 5u) {
    // Sky: twilight above, warm below, slow cloud layer, soft sun.
    let t = clamp(uv.y, 0.0, 1.0);
    color = mix(params.sky.rgb, params.warm.rgb, smoothstep(0.18, 0.92, t) * 0.78);
    let cloud = fbm(vec2f(p.x * 0.007, p.y * 0.018) + vec2f(params.time * 0.006, 0.0));
    color = mix(color, params.paper.rgb, smoothstep(0.48, 0.82, cloud) * 0.5);
    color += sun(vec2f(p.x, p.y + 84.0), vec2f(0.0), 30.0, params.warm.rgb, 0.62);
    let shaft = pow(max(0.0, cos(atan2(p.y + 84.0, p.x) * 6.0)), 24.0) *
      exp(-length(vec2f(p.x, p.y + 84.0)) / 180.0);
    color += params.warm.rgb * shaft * 0.09;
  } else if (mode == 6u) {
    // Horizon: water below, a low sun and its reflection.
    let t = clamp(uv.y, 0.0, 1.0);
    color = mix(params.sky.rgb, params.warm.rgb, smoothstep(0.0, 0.62, t) * 0.82);
    if (t > 0.62) {
      let water = 0.62;
      let depth = (t - water) / 0.38;
      color = mix(mix(params.sky.rgb, params.paper.rgb, 0.45), params.paper.rgb, depth);
      let wave = sin((p.y + 20.0) * 0.13 + params.time * 0.7) * 0.5 +
        sin((p.x + p.y) * 0.07 - params.time * 0.4) * 0.5;
      color += params.warm.rgb * smoothstep(0.72, 1.0, wave) * (1.0 - depth) * 0.1;
      let reflect = exp(-abs(p.x) / 55.0) * (1.0 - depth) * 0.3;
      color += params.warm.rgb * reflect;
      color += params.warm.rgb * smoothstep(0.015, 0.0, abs(t - water)) * 0.28;
    }
    color += sun(vec2f(p.x, p.y + 30.0), vec2f(0.0), 40.0, params.warm.rgb, 0.72);
  } else {
    // Pixel: square stars and a block sun in a limited palette.
    color = params.sky.rgb;
    let cell = floor(p / 14.0);
    let s = hash21(cell);
    let block = step(0.86, s);
    let tint = select(select(params.outer.rgb, params.inner.rgb, s > 0.93), params.warm.rgb, s > 0.97);
    color = mix(color, tint, block);
    let core = step(abs(p.x), 26.0) * step(abs(p.y), 26.0) *
      step(0.22, fract(floor(p.y / 12.0) * 0.5 + 0.5));
    color = mix(color, params.warm.rgb, core);
    color = mix(color, params.ink.rgb, step(abs(p.x), 4.0) * step(abs(p.y), 34.0) * 0.5);
  }
  return vec4f(color, 1.0);
}
