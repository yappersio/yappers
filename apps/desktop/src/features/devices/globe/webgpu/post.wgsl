// One finish per galaxy: CRT radar, 1-bit terminal, bloomed nebula, lens refraction, soft sky,
// warm horizon and nearest-neighbour pixels. The HUD is DOM over this pass and keeps its ink.
@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var bloom: texture_2d<f32>;
@group(0) @binding(2) var radiance: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;

struct Params {
  time: f32,
  aspect: f32,
  pointer: vec2f,
  crt: f32,
  sky: vec4f,
  paper: vec4f,
  ink: vec4f,
  inner: vec4f,
  outer: vec4f,
  warm: vec4f,
  mode: f32,
  bloom: f32,
  pixel: f32,
  pad: f32,
}
@group(0) @binding(4) var<uniform> params: Params;

fn pcg(seed: u32) -> u32 {
  var state = seed * 747796405u + 2891336453u;
  let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
  return (word >> 22u) ^ word;
}
fn hash01(seed: u32) -> f32 {
  return f32(pcg(seed)) * (1.0 / 4294967295.0);
}
fn bayer4(p: vec2u) -> f32 {
  let x = p.x % 4u;
  let y = p.y % 4u;
  let row = array<f32, 4>(0.0, 8.0, 2.0, 10.0);
  let other = array<f32, 4>(12.0, 4.0, 14.0, 6.0);
  let value = select(select(row[x], other[x], y == 1u || y == 3u),
    select(7.0, 13.0, x == 1u || x == 3u), y == 2u);
  return value / 16.0;
}
fn luma(color: vec3f) -> f32 {
  return dot(color, vec3f(0.2126, 0.7152, 0.0722));
}

@fragment fn fs_main(
  @builtin(position) frag: vec4f,
  @location(0) uv: vec2f,
) -> @location(0) vec4f {
  let mode = u32(params.mode + 0.5);
  var sampleUv = uv;
  var centered = (uv - vec2f(0.5)) / 1.02;
  if (mode == 7u) {
    let cells = vec2f(240.0 * params.aspect / max(params.aspect, 1.0), 240.0);
    sampleUv = (floor(uv * cells) + 0.5) / cells;
    centered = (sampleUv - vec2f(0.5)) / 1.02;
  }
  var lookup = centered + vec2f(0.5) + params.pointer * vec2f(0.012, -0.012);
  if (mode == 4u) {
    // A lens ring: a small radial pull around the core.
    let r = length(centered);
    lookup = centered * (1.0 + 0.055 * smoothstep(0.05, 0.38, r) - 0.02 * smoothstep(0.38, 0.55, r)) + vec2f(0.5);
  }
  let fringe = select(centered * select(0.006, 0.012, mode == 3u || mode == 4u), vec2f(0.0), mode == 2u || mode == 7u);
  var color = vec3f(
    textureSampleLevel(src, samp, lookup + fringe, 0.0).r,
    textureSampleLevel(src, samp, lookup, 0.0).g,
    textureSampleLevel(src, samp, lookup - fringe, 0.0).b,
  );
  // Terminal stays a flat two-colour field: no glow or bloom before the dither.
  if (mode != 2u) {
    let irradiance = textureSampleLevel(radiance, samp, lookup, 0.0).rgb;
    let surface = clamp(luma(color) * 2.6, 0.0, 1.0);
    color += irradiance * (0.04 + 0.7 * surface);
    color += textureSampleLevel(bloom, samp, lookup, 0.0).rgb * params.bloom;
  }

  if (mode == 2u) {
    // Strictly two colours, shaded only between paper and ink, with ordered dithering.
    let paper = params.paper.rgb;
    let ink = params.ink.rgb;
    let value = clamp(luma(color) * 1.45, 0.0, 1.0);
    let threshold = bayer4(vec2u(frag.xy)) * 0.9 + 0.05;
    let bit = step(threshold, value);
    color = mix(paper, ink, bit);
    let scan = step(0.5, fract(uv.y * 220.0));
    color *= mix(1.0, 0.86, scan);
  } else if (mode == 7u) {
    // Limited palette and nearest blocks; the whole picture is deliberately coarse.
    let level = floor(clamp(luma(color) * 4.0, 0.0, 3.0));
    let paper = params.paper.rgb;
    let ink = params.ink.rgb;
    color = mix(color, select(select(ink, params.outer.rgb, level > 1.0),
      select(params.inner.rgb, params.warm.rgb, level > 2.5), level > 1.5), 0.55);
    color = mix(paper, color, 0.72);
  } else {
    let scan = step(0.5, fract(uv.y * 200.0));
    color *= mix(mix(1.0, 0.88, params.crt), 1.0, scan);
    color *= 1.0 + sin(uv.y * 60.0 + params.time * 0.9) * 0.018 * params.crt;
    let cell = vec2u(frag.xy);
    let epoch = u32(params.time * 11.0);
    let grain = hash01(cell.x ^ pcg(cell.y ^ pcg(epoch)));
    color = mix(color, vec3f(grain), 0.02 * params.crt);
  }

  if (mode == 4u) {
    // A thin glass ring around the core, over the sampled refraction.
    let r = length(centered);
    let ring = 1.0 - smoothstep(0.0, 0.006, abs(r - 0.22));
    color += params.inner.rgb * ring * 0.35;
    color += params.outer.rgb * (1.0 - smoothstep(0.0, 0.01, abs(r - 0.3))) * 0.12;
  }
  // Sky and horizon keep the backdrop's light in the frame instead of black void.
  if (mode == 5u || mode == 6u) {
    color += params.sky.rgb * params.sky.a * mix(1.0, 0.35, uv.y) * (1.0 - clamp(luma(color), 0.0, 1.0));
  }
  let vignette = 1.0 - smoothstep(0.55, 1.05, length(centered) * 1.9);
  color *= mix(select(0.62, 0.85, mode == 5u || mode == 6u), 1.0, vignette);
  color *= smoothstep(0.0, 2.2, params.time);
  return vec4f(color, 1.0);
}
