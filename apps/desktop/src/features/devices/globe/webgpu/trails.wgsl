// Adapted from vgpu's particle-orbit example (MIT, see LICENSE.vgpu): one coloured light per
// connected peer on its own orbit (lights.orbit), packets as sparks (lights.sparks) between the
// core and a light, through a relay gate (lights.gates) when relayed. Each instance is one trail
// segment, a head halo, a spark or a gate.
struct Params {
  time: f32,
  aspect: f32,
}
@group(0) @binding(0) var<uniform> params: Params;
struct Lights {
  count: f32,
  crt: f32,
  pad: vec2f,
  ember: vec4f,
  relay: vec4f,
  orbit: array<vec4f, 8>,
  color: array<vec4f, 8>,
  sparks: array<vec4f, 16>,
  gates: array<vec4f, 4>,
}
@group(0) @binding(1) var<uniform> lights: Lights;

const POINTS = 192u;
// History spacing: the source pushed one point per 60Hz frame.
const HISTORY_DT = 1.0 / 60.0;
const FOCAL_PX = 360.0;
const HALF_HEIGHT_PX = 240.0;
const HALO_RADIUS_PX = 7.0;
const CORE_RADIUS_PX = 54.0;
// Threshold's dotted globe (nebula.wgsl GLOBE_RADIUS) hides what passes behind it.
const GLOBE_RADIUS_PX = 92.0;
const CORE_FEATHER_PX = 18.0;

fn orbit(index: u32, time: f32) -> vec3f {
  let o = lights.orbit[index];
  let angle = time * o.y + o.w;
  let tilt = select(0.62, 0.34, u32(lights.crt + 0.5) == 6u);
  let local = vec2f(cos(angle) * o.x, sin(angle) * o.x * tilt);
  let c = cos(o.z);
  let s = sin(o.z);
  let xy = vec2f(local.x * c - local.y * s, local.x * s + local.y * c);
  let z = select(3.2 + sin(angle) * 0.28, 3.2 + sin(angle) * 0.1, u32(lights.crt + 0.5) == 6u);
  return vec3f(xy, z);
}

fn project(p: vec3f) -> vec2f {
  return p.xy * (FOCAL_PX / max(p.z, 0.01));
}

fn coreVisibility(p: vec3f) -> f32 {
  let behind = smoothstep(3.2, 3.32, p.z);
  let radius = select(CORE_RADIUS_PX, GLOBE_RADIUS_PX, u32(lights.crt + 0.5) == 2u);
  let core = 1.0 - smoothstep(
    radius - CORE_FEATHER_PX,
    radius + CORE_FEATHER_PX,
    length(project(p)),
  );
  return 1.0 - behind * core;
}

fn clip(px: vec2f, aspect: f32) -> vec4f {
  return vec4f(px.x / (HALF_HEIGHT_PX * aspect), px.y / HALF_HEIGHT_PX, 0.0, 1.0);
}

struct VertexOut {
  @builtin(position) position: vec4f,
  @location(0) color: vec3f,
  @location(1) alpha: f32,
  @location(2) local: vec2f,
  @location(3) halo: f32,
}

@vertex fn vs_main(
  @builtin(vertex_index) vertex: u32,
  @builtin(instance_index) instance: u32,
) -> VertexOut {
  var quad = array<vec2f, 6>(
    vec2f(0.0, -1.0), vec2f(1.0, -1.0), vec2f(0.0, 1.0),
    vec2f(0.0, 1.0), vec2f(1.0, -1.0), vec2f(1.0, 1.0),
  );
  let corner = quad[vertex];
  var out: VertexOut;
  out.local = corner;
  out.halo = 1.0;
  out.alpha = 0.0;
  out.color = vec3f(0.0);
  out.position = vec4f(2.0, 2.0, 0.0, 1.0);

  let lightsEnd = 8u * POINTS;
  if (instance >= lightsEnd + 16u) {
    // Relay gates.
    let gate = lights.gates[instance - lightsEnd - 16u];
    if (gate.w < 0.5) { return out; }
    let centered = vec2f(corner.x * 2.0 - 1.0, corner.y);
    out.position = clip(project(gate.xyz) + centered * HALO_RADIUS_PX * 1.3, params.aspect);
    out.local = centered;
    out.color = lights.relay.rgb;
    out.alpha = 0.9;
    return out;
  }
  if (instance >= lightsEnd) {
    // Sparks: one packet between the core and a light.
    let spark = lights.sparks[instance - lightsEnd];
    let relayed = spark.w >= 0.0;
    let duration = select(1.3, 2.1, relayed);
    let u = (params.time - spark.y) / duration;
    if (spark.y < 0.0 || u < 0.0 || u > 1.0) { return out; }
    let index = u32(spark.x);
    let t = select(1.0 - u, u, spark.z > 0.0);
    let core = vec3f(0.0, 0.0, 3.2);
    let head = orbit(index, params.time);
    var p = mix(core, head, t);
    if (relayed) {
      let gate = lights.gates[u32(spark.w)].xyz;
      p = select(mix(gate, head, t * 2.0 - 1.0), mix(core, gate, t * 2.0), t < 0.5);
    }
    p.y += sin(t * 3.1415926) * 0.12;
    let centered = vec2f(corner.x * 2.0 - 1.0, corner.y);
    out.position = clip(project(p) + centered * 4.5, params.aspect);
    out.local = centered;
    out.color = select(lights.color[index].rgb, lights.relay.rgb, relayed) * 1.6 + vec3f(0.25);
    out.alpha = 1.0;
    return out;
  }
  let trail = instance / POINTS;
  let segment = instance % POINTS;
  if (f32(trail) >= lights.count) { return out; }
  out.color = lights.color[trail].rgb;
  out.halo = 0.0;

  let mode = u32(lights.crt + 0.5);
  if (segment == POINTS - 1u) {
    // Head halo: a small screen-aligned quad with a radial falloff. Radar lights flare as its
    // sweep line crosses their bearing.
    let headPosition = orbit(trail, params.time);
    let head = project(headPosition);
    let centered = vec2f(corner.x * 2.0 - 1.0, corner.y);
    var flare = 1.0;
    if (mode == 1u) {
      let bearing = atan2(headPosition.y, headPosition.x);
      let sweep = params.time * 0.8;
      let delta = abs(atan2(sin(bearing - sweep), cos(bearing - sweep)));
      flare = 1.0 + (1.0 - smoothstep(0.0, 0.45, delta)) * 1.1;
    }
    out.position = clip(head + centered * HALO_RADIUS_PX * flare, params.aspect);
    out.local = centered;
    out.alpha = smoothstep(1.2, 2.4, params.time) * coreVisibility(headPosition) *
      lights.color[trail].a * flare;
    out.halo = 1.0;
    return out;
  }

  if (mode == 1u && (segment % 7u) < 3u) { return out; }
  // Threshold draws its links as dot runs, like the globe.
  if (mode == 2u && (segment % 6u) < 3u) { return out; }
  if (mode == 7u && (segment % 5u) < 2u) { return out; }
  let fade = 1.0 - f32(segment + 1u) / f32(POINTS);
  let t0 = params.time - f32(segment) * HISTORY_DT;
  let t1 = params.time - f32(segment + 1u) * HISTORY_DT;
  let orbit0 = orbit(trail, t0);
  let orbit1 = orbit(trail, t1);
  let p0 = project(orbit0);
  let p1 = project(orbit1);
  let dir = p1 - p0;
  let axis = dir / max(length(dir), 0.0001);
  let perp = vec2f(-axis.y, axis.x);
  let halfWidth = (1.4 * fade + 0.5) * 0.5;
  let px = mix(p0, p1, corner.x) + perp * halfWidth * corner.y;
  out.position = clip(px, params.aspect);
  let visibility = mix(coreVisibility(orbit0), coreVisibility(orbit1), corner.x);
  out.alpha = 0.85 * fade * fade * smoothstep(1.2, 2.4, params.time) * visibility * lights.color[trail].a;
  out.halo = 0.0;
  return out;
}

@fragment fn fs_main(
  @location(0) color: vec3f,
  @location(1) alpha: f32,
  @location(2) local: vec2f,
  @location(3) halo: f32,
) -> @location(0) vec4f {
  // Halo: canvas radial-gradient stops 1.0 at the center, 0.5 midway, 0 at the rim.
  let mode = u32(lights.crt + 0.5);
  let r = length(local);
  let ring = select(
    clamp(mix(0.5, 0.0, (r - 0.5) * 2.0), 0.0, 1.0),
    mix(1.0, 0.5, r * 2.0),
    r < 0.5,
  );
  var a = mix(alpha, ring, halo);
  if (mode == 1u) {
    a *= select(step(0.5, fract(local.y * 2.0)), 1.0, halo > 0.5);
  } else if (mode == 7u) {
    a *= select(step(0.5, fract(local.y * 2.5)), 1.0, halo > 0.5);
  }
  return vec4f(color, a);
}
