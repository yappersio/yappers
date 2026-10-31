export const vertex = `
attribute vec2 point;
varying mediump vec2 uv;
void main() { uv = point * .5 + .5; gl_Position = vec4(point, 0., 1.); }
`;
export const fragment = `
precision mediump float;
uniform sampler2D before;
uniform sampler2D after;
uniform float progress;
uniform float arrival;
uniform vec3 ink;
uniform vec3 paper;
varying mediump vec2 uv;
void main() {
  vec2 at = vec2(uv.x, 1. - uv.y);
  vec2 cell = floor(at * 128.);
  vec2 lo = mod(cell, 2.), hi = mod(floor(cell / 2.), 2.);
  float rank = (mod(lo.x + lo.y, 2.) * 8. + lo.y * 4. +
    mod(hi.x + hi.y, 2.) * 2. + hi.y + .5) / 16.;
  float edge = progress * progress * (3. - 2. * progress) * 2.3 - .15;
  float distance = at.x + at.y - edge;
  float hold = smoothstep(0., .25, progress) * (1. - smoothstep(.7, 1., progress));
  if (arrival > .5) at.x += (rank - .5) * hold * step(.65, rank) * .12;
  vec3 axis = paper - ink;
  float a = dot(texture2D(before, at).rgb - ink, axis) / dot(axis, axis);
  float b = dot(texture2D(after, at).rgb - ink, axis) / dot(axis, axis);
  float mask = step(rank, clamp(.5 - distance / .24, 0., 1.));
  float level = mix(step(rank, a), step(rank, b), mask);
  gl_FragColor = vec4(mix(ink, paper, level),
    arrival > .5 ? hold : step(abs(distance), .12));
}
`;
