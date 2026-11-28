// Emitter field derived from the frame itself: bright scene pixels occlude
// with a faint bounce tint, the orbs are stamped analytically as emitters.
@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

struct Params {
  time: f32,
  aspect: f32,
}
@group(0) @binding(2) var<uniform> params: Params;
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
@group(0) @binding(3) var<uniform> lights: Lights;

const FOCAL_PX = 360.0;
const FRAME = 480.0;
// Luminance above this reads as solid geometry in the light field.
const OCCLUDER_THRESHOLD = 0.30;

fn orbit(index: u32, time: f32) -> vec3f {
  let o = lights.orbit[index];
  let angle = time * o.y + o.w;
  let local = vec2f(cos(angle) * o.x, sin(angle) * o.x * 0.62);
  let c = cos(o.z);
  let s = sin(o.z);
  let xy = vec2f(local.x * c - local.y * s, local.x * s + local.y * c);
  return vec3f(xy, 3.2 + sin(angle) * 0.28);
}

fn headUv(index: u32, time: f32, aspect: f32) -> vec2f {
  let p = orbit(index, time);
  let px = p.xy * (FOCAL_PX / max(p.z, 0.01));
  return vec2f(0.5 + px.x / (FRAME * aspect), 0.5 - px.y / FRAME);
}

@fragment fn fs_main(@location(0) uv: vec2f) -> @location(0) vec4f {
  let sampled = textureSampleLevel(scene, samp, uv, 0.0).rgb;
  let luminance = dot(sampled, vec3f(0.2126, 0.7152, 0.0722));
  var radiance = vec3f(0.0);
  var occupancy = 0.0;
  if (luminance > OCCLUDER_THRESHOLD) {
    radiance = sampled * 0.22;
    occupancy = 1.0;
  }

  let p = (uv - vec2f(0.5)) * vec2f(params.aspect, 1.0);

  // Diffuse ember: a small gaussian whose radius is the look's core size in normalized height.
  if (lights.ember.a > 0.001) {
    let emberDistance = length(p) / lights.ember.a;
    let emberFalloff = exp(-emberDistance * emberDistance * 2.0);
    if (emberFalloff > 0.05) {
      radiance = lights.ember.rgb * emberFalloff;
      occupancy = 1.0;
    }
  }

  for (var i = 0u; i < u32(lights.count); i++) {
    let head = (headUv(i, params.time, params.aspect) - uv) *
      vec2f(params.aspect, 1.0);
    if (length(head) < 0.013) {
      radiance = lights.color[i].rgb * 4.0 * lights.color[i].a;
      occupancy = 1.0;
    }
  }

  return vec4f(radiance, occupancy);
}
