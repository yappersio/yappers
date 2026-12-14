// Static Night Transit portal art. All seven glows reuse one cleared scratch surface.
import type { Bake2D, BakeSurface } from "./bakeRecipes";

function annulus(ctx: Bake2D, c: number, inner: number, outer: number): void {
  ctx.beginPath();
  ctx.arc(c, c, outer, 0, Math.PI * 2);
  ctx.arc(c, c, Math.max(0, inner), 0, Math.PI * 2, true);
  ctx.fill("evenodd");
}

/** An outer box-shadow of a circle of radius `r`: the disc grown by `spread`, blurred, clipped to outside the circle. */
function outerGlow(ctx: Bake2D, scratch: BakeSurface, c: number, r: number, spread: number, blur: number, color: string): void {
  const glow = scratch.ctx;
  glow.clearRect(0, 0, scratch.canvas.width, scratch.canvas.height);
  glow.save();
  glow.filter = blur > 0 ? `blur(${(blur / 2).toFixed(2)}px)` : "none";
  glow.fillStyle = color;
  glow.beginPath();
  glow.arc(c, c, r + spread, 0, Math.PI * 2);
  glow.fill();
  glow.filter = "none";
  glow.globalCompositeOperation = "destination-out";
  glow.fillStyle = "#000";
  glow.beginPath();
  glow.arc(c, c, r, 0, Math.PI * 2);
  glow.fill();
  glow.restore();
  ctx.drawImage(scratch.canvas, 0, 0);
}

/** An inset box-shadow of a circle of radius `r`: its colour inside the circle, minus a blurred disc `spread` smaller. */
function innerGlow(ctx: Bake2D, scratch: BakeSurface, c: number, r: number, spread: number, blur: number, color: string): void {
  const inner = scratch.ctx;
  inner.clearRect(0, 0, scratch.canvas.width, scratch.canvas.height);
  inner.save();
  inner.fillStyle = color;
  inner.beginPath();
  inner.arc(c, c, r, 0, Math.PI * 2);
  inner.fill();
  inner.globalCompositeOperation = "destination-out";
  inner.filter = blur > 0 ? `blur(${(blur / 2).toFixed(2)}px)` : "none";
  inner.fillStyle = "#000";
  inner.beginPath();
  inner.arc(c, c, Math.max(0, r - spread), 0, Math.PI * 2);
  inner.fill();
  inner.filter = "none";
  inner.globalCompositeOperation = "destination-in";
  inner.beginPath();
  inner.arc(c, c, r, 0, Math.PI * 2);
  inner.fill();
  inner.restore();
  ctx.drawImage(scratch.canvas, 0, 0);
}

function sweepArc(
  ctx: Bake2D,
  c: number,
  k: number,
  radius: number,
  width: number,
  from: number,
  stops: readonly (readonly [number, string])[],
  glow: string,
): void {
  const gradient = ctx.createConicGradient(-Math.PI / 2 + from, c, c);
  for (const [offset, color] of stops) gradient.addColorStop(offset, color);
  ctx.save();
  ctx.shadowColor = glow;
  ctx.shadowBlur = 8 * k;
  ctx.fillStyle = gradient;
  annulus(ctx, c, (radius - width) * k, radius * k);
  ctx.restore();
}

/** One level of the ring: `.ring__core` (seven shadows), `.ring__ab`, `.ring__ticks` and both sweeps, in one texture. */
export function paintTransitRing(ctx: Bake2D, scratch: BakeSurface, R: number, k: number): void {
  const c = scratch.canvas.width / 2;
  const r = R * k;
  // The core: outer shadows, the last listed at the bottom; then the inset ones.
  outerGlow(ctx, scratch, c, r, 26 * k, 90 * k, "rgba(69,227,255,.22)");
  outerGlow(ctx, scratch, c, r, 8 * k, 26 * k, "rgba(69,227,255,.62)");
  outerGlow(ctx, scratch, c, r, 5 * k, 0, "rgba(69,227,255,.62)");
  outerGlow(ctx, scratch, c, r, 2 * k, 0, "rgba(236,252,255,.98)");
  innerGlow(ctx, scratch, c, r, 28 * k, 110 * k, "rgba(255,120,60,.18)");
  innerGlow(ctx, scratch, c, r, 6 * k, 26 * k, "rgba(255,150,70,.55)");
  innerGlow(ctx, scratch, c, r, 2 * k, 0, "rgba(255,196,130,.75)");
  // The magenta offset ring (`--o: 3px`, translated 2, 1).
  ctx.save();
  ctx.translate(2 * k, 1 * k);
  ctx.fillStyle = "rgba(255,90,180,.45)";
  annulus(ctx, c, (R + 3) * k, (R + 4.5) * k);
  ctx.restore();
  // The tick collar: 90 ticks of .7 degrees on a band 7 to 2 px inside `r + 18`.
  ctx.save();
  ctx.globalAlpha = 0.8;
  ctx.fillStyle = "rgba(168,243,255,.85)";
  const outer = (R + 18) * k;
  for (let tick = 0; tick < 90; tick += 1) {
    const from = -Math.PI / 2 + (tick * 4 * Math.PI) / 180;
    const to = from + (0.7 * Math.PI) / 180;
    ctx.beginPath();
    ctx.arc(c, c, outer - 2 * k, from, to);
    ctx.arc(c, c, outer - 7 * k, to, from, true);
    ctx.closePath();
    ctx.fill();
  }
  ctx.restore();
  sweepArc(ctx, c, k, R + 30, 2.5, 0, [
    [0, "rgba(69,227,255,0)"],
    [0.64, "rgba(69,227,255,0)"],
    [0.86, "rgba(69,227,255,.85)"],
    [0.88, "#fff"],
    [0.884, "rgba(255,255,255,0)"],
    [1, "rgba(255,255,255,0)"],
  ], "rgba(69,227,255,.9)");
  sweepArc(ctx, c, k, R - 16, 2, Math.PI, [
    [0, "rgba(255,162,76,0)"],
    [0.7, "rgba(255,162,76,0)"],
    [0.92, "rgba(255,162,76,.9)"],
    [0.94, "#FFE3C2"],
    [0.943, "rgba(255,227,194,0)"],
    [1, "rgba(255,227,194,0)"],
  ], "rgba(255,162,76,.9)");
}
