// Horizon's motion curves (design-system 4.4; the mockup's motion tokens):
// the easing the pack's one-shots share and the small decor's one-shots and
// functional loops. Raw durations are allowed here (plan 6.6).

// ---------------------------------------------------------------------------
// Tokens.

/** `--spring-lift` (500, 32): hover lifts and presses. */
const SPRING_LIFT =
  "linear(0, 0.047, 0.156, 0.295, 0.446, 0.585, 0.706, 0.807, 0.888, 0.947, 0.988, 1.015, " +
  "1.031, 1.038, 1.039, 1.036, 1.032, 1.026, 1.02, 1.015, 1.01, 1.007, 1.004, 1.002, 1, 0.999, " +
  "0.999, 0.999, 1)";
/** `--ease-out`. */
export const EASE_OUT = "cubic-bezier(0.22, 1, 0.36, 1)";

/** The focused beacon's orbit turns once in 26 s. */
export const ORBIT_MS = 26_000;
/** A beacon's sonar ring (`.sonar.go`). */
const SONAR_MS = 1_600;
/** The delivered tick's pop (`.tick.pop`). */
const TICK_POP_MS = 420;
/** A message's arrival: the light's sweep and the fresh tint's fade. */
const SWEEP_MS = 1_100;
const SWEEP_DELAY_MS = 120;
const FRESH_MS = 1_800;

/** One sonar ring leaving a beacon (scale 1 to 2.4, fading out). */
export function sonarAnimation(ring: Element): Animation {
  return ring.animate(
    [
      { transform: "scale(1)", opacity: 0.9 },
      { transform: "scale(2.4)", opacity: 0 },
    ],
    { duration: SONAR_MS, easing: EASE_OUT },
  );
}

// ---------------------------------------------------------------------------
// Easing.

export const easeInOutSine = (t: number): number => -(Math.cos(Math.PI * t) - 1) / 2;

// ---------------------------------------------------------------------------
// The small decor's one-shots and functional loops (transform and opacity).

/** `--dur-*` of the speaking ring (`speak`, 3.4 s) and the list's breath (`breathe-sm`, 1.9 s). */
const SPEAK_MS = 3_400;
const BREATHE_MS = 1_900;
const EASE_IN_OUT = "ease-in-out";

const scale = (value: number) => `scale(${value})`;

/**
 * A speaking ring's animations: on the voice stage the ring's own beat
 * (`speak`), its glow (`speak-glow`) and the widening halo (`speak-halo`); in
 * a list the glow's breath (`breathe-sm`). Phase-locked to the document
 * timeline, so every ring of one person beats in step.
 */
export function speakAnimations(ring: Element, stage: boolean): Animation[] {
  const glow = ring.querySelector('[data-part="glow"]');
  const halo = ring.querySelector('[data-part="halo"]');
  const animations: Animation[] = [];
  const period = stage ? SPEAK_MS : BREATHE_MS;
  if (stage) {
    const beats: Array<[number, number]> = [
      [0, 1], [0.08, 1.045], [0.16, 1.015], [0.24, 1.06], [0.34, 1.02], [0.44, 1.05],
      [0.56, 1.01], [0.66, 1.04], [0.76, 1], [0.88, 1.03], [1, 1],
    ];
    animations.push(
      ring.animate(beats.map(([offset, value]) => ({ offset, transform: scale(value) })), {
        duration: SPEAK_MS,
        iterations: Infinity,
        easing: EASE_IN_OUT,
      }),
    );
    if (glow !== null) {
      const glowKeys: Array<[number, number, number]> = [
        [0, 0.55, 0.94], [0.08, 0.95, 1.02], [0.24, 1, 1.04], [0.56, 0.6, 0.97],
        [0.66, 0.9, 1.01], [0.76, 0.45, 0.94], [1, 0.55, 0.94],
      ];
      animations.push(
        glow.animate(
          glowKeys.map(([offset, opacity, value]) => ({ offset, opacity, transform: scale(value) })),
          { duration: SPEAK_MS, iterations: Infinity, easing: EASE_IN_OUT },
        ),
      );
    }
    if (halo !== null) {
      animations.push(
        halo.animate(
          [
            { offset: 0, transform: scale(1), opacity: 0.8 },
            { offset: 0.6, transform: scale(1.32), opacity: 0 },
            { offset: 1, transform: scale(1.32), opacity: 0 },
          ],
          { duration: SPEAK_MS, iterations: Infinity, easing: "ease-out" },
        ),
      );
    }
  } else if (glow !== null) {
    animations.push(
      glow.animate(
        [
          { offset: 0, opacity: 0.35, transform: scale(0.9) },
          { offset: 0.5, opacity: 1, transform: scale(1.08) },
          { offset: 1, opacity: 0.35, transform: scale(0.9) },
        ],
        { duration: BREATHE_MS, iterations: Infinity, easing: EASE_IN_OUT },
      ),
    );
  }
  const now = document.timeline.currentTime;
  if (typeof now === "number") {
    for (const animation of animations) animation.startTime = Math.floor(now / period) * period;
  }
  return animations;
}

/** The delivered tick: the first stroke slides 2 units back, the second appears, the glyph pops. */
export function tickAnimations(glyph: HTMLElement): Animation[] {
  const first = glyph.querySelector('[data-part="first"]');
  const second = glyph.querySelector('[data-part="second"]');
  const animations = [
    glyph.animate(
      [{ transform: scale(1) }, { offset: 0.4, transform: scale(1.35) }, { transform: scale(1) }],
      { duration: TICK_POP_MS, easing: SPRING_LIFT },
    ),
  ];
  if (first !== null) {
    animations.push(
      first.animate([{ transform: "translateX(0px)" }, { transform: "translateX(-1.33px)" }], {
        duration: TICK_POP_MS,
        easing: SPRING_LIFT,
      }),
    );
  }
  if (second !== null) {
    animations.push(
      second.animate([{ opacity: 0 }, { opacity: 1 }], {
        duration: 380,
        delay: 90,
        easing: EASE_OUT,
        fill: "backwards",
      }),
    );
  }
  return animations;
}

/**
 * An arriving group's one-shots: the fresh tint fading out over 1.8 s, and
 * the light's sweep crossing it (a 250 %-wide gradient moving from -72 % to
 * 24 % of its width, the mockup's `background-position` 120 % to -40 %).
 */
export function arrivalAnimations(tint: Element, sweep: Element): Animation[] {
  return [
    tint.animate([{ opacity: 1 }, { opacity: 0 }], {
      duration: FRESH_MS,
      easing: EASE_OUT,
      fill: "both",
    }),
    sweep.animate(
      [
        { transform: "translateX(-72%)", opacity: 1 },
        { transform: "translateX(24%)", opacity: 0 },
      ],
      { duration: SWEEP_MS, delay: SWEEP_DELAY_MS, easing: EASE_OUT, fill: "both" },
    ),
  ];
}
