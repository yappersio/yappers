// One procedural backdrop per galaxy: radar, dot-matrix globe, nebula, bokeh, sky, horizon, pixels.
// Every colour arrives from the look's tokens; this pass adds no palette of its own.
struct Params {
  time: f32,
  aspect: f32,
  // The scene target in device pixels, for backdrops drawn on the pixel grid.
  size: vec2f,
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
  // Through i32: a negative f32 converts to u32 as 0, which gave every cell left of or above the
  // centre the same hash and drew the pixel stars and the bokeh as bars and rectangles.
  return f32(pcg(bitcast<u32>(i32(p.x)) ^ pcg(bitcast<u32>(i32(p.y))))) * (1.0 / 4294967295.0);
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
// Threshold's globe: a dot-matrix sphere on the device-pixel grid, centred on the core.
const GLOBE_RADIUS = 92.0;
const GLOBE_TILT = 0.42;
const DEG = 0.0174532925;

/** Coverage of the globe at one pixel (0 none, 0.5 shading dot, 1 line dot); post inks it. */
fn globe(frag: vec2f) -> f32 {
  // Dots sit on a grid of whole device pixels around a pixel corner, so each is a crisp square:
  // 2 px across at 1x, 4 px at 2x.
  let unit = params.size.y / FRAME;
  let pitch = max(4.0, round(unit * 5.0));
  let half = max(0.5, round(pitch * 0.2) - 0.5);
  let centre = floor(params.size * 0.5);
  let index = floor((frag - centre) / pitch + vec2f(0.5));
  let offset = frag - (centre + index * pitch);
  let lineDot = max(abs(offset.x), abs(offset.y)) <= half;
  let shadeDot = offset.x == -0.5 && offset.y == -0.5;
  // The dot's place on the sphere, screen-up positive, in globe radii.
  let q = vec2f(index.x, -index.y) * pitch / unit / GLOBE_RADIUS;
  let d2 = dot(q, q);
  let spacing = pitch / unit / GLOBE_RADIUS;
  if (abs(sqrt(d2) - 1.0) < spacing * 0.5) { return select(0.0, 1.0, lineDot); }
  if (d2 >= 1.0) { return 0.0; }
  let n = vec3f(q, sqrt(1.0 - d2));
  // Pole tipped toward the viewer, then a slow spin about the globe's own axis.
  let c = cos(GLOBE_TILT);
  let s = sin(GLOBE_TILT);
  let g = vec3f(n.x, n.y * c + n.z * s, -n.y * s + n.z * c);
  let lat = asin(clamp(g.y, -1.0, 1.0));
  let lon = atan2(g.x, g.z) + params.time * 0.06;
  // About one dot wide on screen; near the rim the lines thin out rather than clump.
  let reachAngle = spacing * 0.5 / max(n.z, 0.75);
  let latGap = abs(lat - round(lat / (20.0 * DEG)) * 20.0 * DEG);
  let lonGap = abs(lon - round(lon / (30.0 * DEG)) * 30.0 * DEG) * cos(lat);
  // Lines stop short of the rim and the poles, where they would merge into a solid edge.
  let clear = sqrt(d2) < 1.0 - spacing * 1.5;
  let onLat = latGap < reachAngle && abs(lat) < 65.0 * DEG;
  let onLon = lonGap < reachAngle && abs(lat) < 66.0 * DEG;
  if (clear && (onLat || onLon)) { return select(0.0, 1.0, lineDot); }
  // 1-bit shading: single-pixel dots on the side facing the light, none on the far side.
  let light = dot(n, normalize(vec3f(-0.55, 0.5, 0.67)));
  let cell = vec2u(index + vec2f(4096.0));
  let even = ((cell.x + cell.y) & 1u) == 0u;
  let sparse = (cell.x & 1u) == 0u && (cell.y & 1u) == 0u;
  let lit = (light > 0.6 && even) || (light > 0.25 && sparse);
  return select(0.0, 0.5, shadeDot && lit);
}

fn sun(p: vec2f, centre: vec2f, radius: f32, color: vec3f, strength: f32) -> vec3f {
  let d = length(p - centre);
  let body = 1.0 - smoothstep(radius * 0.82, radius, d);
  let halo = exp(-d * d / max(radius * radius * 14.0, 0.001)) * 0.4;
  return color * (body * strength + halo * strength * 0.55);
}

@fragment fn fs_main(
  @builtin(position) frag: vec4f,
  @location(0) uv: vec2f,
) -> @location(0) vec4f {
  let p = (uv - vec2f(0.5)) * vec2f(params.aspect, 1.0) * FRAME;
  let mode = u32(params.mode + 0.5);
  var color = params.paper.rgb;

  if (mode == 1u) {
    // Relay: three thin range rings, bearing ticks every 30°, one dim sweep.
    let radius = length(p);
    let ring = abs(fract(radius / 62.0) - 0.5);
    let rings = (1.0 - smoothstep(0.0, 0.018, ring)) * step(radius, 186.0);
    let angle = atan2(p.y, p.x);
    let sweep = pow(max(0.0, cos(angle - params.time * 0.8)), 30.0) * 0.22 *
      (1.0 - smoothstep(20.0, 190.0, radius));
    let bearing = step(0.9, fract((angle + PI) / (2.0 * PI) * 12.0)) * step(150.0, radius) * step(radius, 162.0);
    color += params.sky.rgb * (rings * 0.28 + bearing * 0.18);
    color += params.ink.rgb * sweep;
    color += params.ink.rgb * exp(-radius * radius / 14000.0) * 0.06;
  } else if (mode == 2u) {
    // Threshold: a dotted globe drawn as coverage on black; the post pass maps it to paper and ink.
    color = vec3f(globe(frag.xy));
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
    let home = floor((p + drift) / cellSize);
    // A disc may reach past its own cell, so each pixel sums its neighbours' discs too; one cell
    // alone cut every disc off square at the cell edge.
    for (var dy = -1; dy <= 1; dy++) {
      for (var dx = -1; dx <= 1; dx++) {
        let cell = home + vec2f(f32(dx), f32(dy));
        let local = (p + drift) / cellSize - cell - 0.5;
        let rnd = hash21(cell);
        let centre = vec2f(hash21(cell + 7.0) - 0.5, hash21(cell + 13.0) - 0.5) * 0.45;
        let disc = 1.0 - smoothstep(0.18, 0.34 + rnd * 0.22, length(local - centre));
        let tint = select(params.outer.rgb, params.inner.rgb, rnd > 0.5);
        color += tint * disc * 0.2 + params.warm.rgb * disc * rnd * 0.08;
      }
    }
    color += params.inner.rgb * exp(-dot(p, p) / 15000.0) * 0.18;
  } else if (mode == 5u) {
    // Sky: twilight above, warm below, slow cloud layer, soft sun.
    let t = clamp(uv.y, 0.0, 1.0);
    color = mix(params.sky.rgb, params.warm.rgb, smoothstep(0.18, 0.92, t) * 0.78);
    let cloud = fbm(vec2f(p.x * 0.007, p.y * 0.018) + vec2f(params.time * 0.006, 0.0));
    color = mix(color, params.paper.rgb, smoothstep(0.48, 0.82, cloud) * 0.5);
    let shaft = pow(max(0.0, cos(atan2(p.y, p.x) * 6.0)), 24.0) *
      exp(-length(p) / 180.0);
    color += params.warm.rgb * shaft * 0.06;
  } else if (mode == 6u) {
    // Horizon: navy dusk, a narrow warm band, a small sun half below the line, dark water.
    let t = clamp(uv.y, 0.0, 1.0);
    let water = 0.62;
    let horizonPx = (water - 0.5) * FRAME;
    let line = 1.0 - smoothstep(0.0, 2.0, abs(p.y - horizonPx));
    if (t < water) {
      let band = smoothstep(0.44, water, t);
      let navy = params.paper.rgb * 0.45;
      color = mix(navy, params.warm.rgb, band * 0.82);
      color += sun(vec2f(p.x, p.y - horizonPx), vec2f(0.0), 18.0, params.warm.rgb, 0.7);
      color += params.warm.rgb * line * 0.15;
    } else {
      let depth = (t - water) / (1.0 - water);
      color = mix(params.paper.rgb * 0.5, params.paper.rgb * 0.18, depth);
      let wave = sin((p.y + 20.0) * 0.16 + params.time * 0.6) * 0.5 +
        sin((p.x + p.y) * 0.08 - params.time * 0.35) * 0.5;
      color += params.warm.rgb * smoothstep(0.82, 1.0, wave) * (1.0 - depth) * 0.05;
      let reflect = exp(-abs(p.x) / 9.0) * (1.0 - depth) * 0.32;
      color += params.warm.rgb * reflect;
      color += params.warm.rgb * line * 0.15;
    }
  } else {
    // Pixel: square stars and a block sun in a limited palette, on the look's paper.
    color = params.paper.rgb;
    let cell = floor(p / 14.0);
    let s = hash21(cell);
    // One cell in fourteen: with every cell hashed apart this already reads as a starfield.
    let block = step(0.93, s);
    let tint = select(select(params.outer.rgb, params.inner.rgb, s > 0.965), params.warm.rgb, s > 0.985);
    color = mix(color, tint, block);
    let core = step(abs(p.x), 26.0) * step(abs(p.y), 26.0) *
      step(0.22, fract(floor(p.y / 12.0) * 0.5 + 0.5));
    color = mix(color, params.warm.rgb, core);
    color = mix(color, params.ink.rgb, step(abs(p.x), 4.0) * step(abs(p.y), 34.0) * 0.5);
  }
  return vec4f(color, 1.0);
}
