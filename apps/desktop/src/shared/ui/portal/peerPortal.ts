// The peer portal (design-system 5.3.7): opening a conversation from People,
// Home, a pinned person or the command palette. Phase A: a clone of the
// source avatar flies from its rectangle to the conversation header avatar
// (a FLIP transform sampled from the experience's soft spring over 420 ms)
// and holds on landing, while the stage fades out by 120 ms (`coverAt`).
// Phase B (nominally from 200): the conversation fades in with an 8 px rise
// over 280 ms and the clone fades out over the real header avatar in the
// last 60 ms. The pack's accent plays on the clone with phase A's start
// time. Reduced motion never reaches this director (the engine plays a
// 160 ms crossfade). Raw durations are allowed in this module (plan 6.6).

import { LOOKS } from "../../theme/experiences";
import type { PortalContext, PortalDirector, PortalKit, PreparedPortal } from "../../theme/themePack";
import { choreograph, type Choreography, type LayerAnimation } from "../motion/choreograph";
import { curveKeyframes, sampleCurve } from "../motion/sampleCurve";
import { EXPERIENCE_SPRINGS, springCurve } from "../motion/springs";
import { PORTAL_LAYER_ATTRIBUTE } from "./types";
import { syncAnatomy } from "../anatomy";

export const PEER_DURATION_MS = 520;
export const PEER_COVER_AT_MS = 120;
export const PEER_REVEAL_AT_MS = 200;
const FLIGHT_MS = 420;
const STAGE_IN_MS = 280;
const STAGE_RISE_PX = 8;
const CLONE_OUT_DELAY_MS = 260;
const CLONE_OUT_MS = 60;
/** Where the header avatar lands when the destination has not reported it (from the stage's corner). */
const FALLBACK_TARGET = { inset: 16, size: 32 };

function centre(rect: DOMRect): { x: number; y: number } {
  return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
}

/** The avatar image under the origin's centre, if the page shows one there. */
function sourceImage(doc: Document, origin: DOMRect, zoom: number): string | null {
  const point = centre(origin);
  for (const element of doc.elementsFromPoint(point.x * zoom, point.y * zoom)) {
    if (element instanceof HTMLImageElement && element.currentSrc !== "") return element.currentSrc;
  }
  return null;
}

function buildClone(ctx: PortalContext, origin: DOMRect, src: string | null): { layer: HTMLElement; clone: HTMLElement } {
  const doc = ctx.root.ownerDocument;
  const layer = doc.createElement("div");
  layer.setAttribute(PORTAL_LAYER_ATTRIBUTE, "");
  layer.setAttribute("aria-hidden", "true");
  layer.dataset.scope = "portal";
  layer.dataset.part = "peer-clone";
  syncAnatomy(layer);
  Object.assign(layer.style, {
    left: `${origin.x}px`,
    top: `${origin.y}px`,
    width: `${origin.width}px`,
    height: `${origin.height}px`,
  });
  let clone: HTMLElement;
  if (src !== null) {
    const image = doc.createElement("img");
    image.alt = "";
    image.decoding = "async";
    image.src = src;
    clone = image;
  } else {
    clone = doc.createElement("span");
  }
  clone.dataset.part = "peer-avatar";
  syncAnatomy(clone);
  layer.append(clone);
  return { layer, clone };
}

/** A director for one peer portal; `accent` is the active pack's `peerAccent`. */
export function createPeerDirector(accent: PortalKit["peerAccent"]): PortalDirector {
  return {
    duration: PEER_DURATION_MS,
    coverAt: PEER_COVER_AT_MS,
    revealAt: PEER_REVEAL_AT_MS,
    async prepare(req, ctx): Promise<PreparedPortal> {
      const stage = ctx.regions.stage;
      const origin =
        req.from.origin ?? new DOMRect(stage.rect.x + stage.rect.width / 2 - 20, stage.rect.y + stage.rect.height / 2 - 20, 40, 40);
      const target =
        req.to.target ??
        new DOMRect(
          stage.rect.x + FALLBACK_TARGET.inset,
          stage.rect.y + FALLBACK_TARGET.inset,
          FALLBACK_TARGET.size,
          FALLBACK_TARGET.size,
        );
      const zoom = ctx.viewport.w > 0 ? window.innerWidth / ctx.viewport.w : 1;
      const { layer, clone } = buildClone(ctx, origin, sourceImage(ctx.root.ownerDocument, origin, zoom));
      ctx.root.append(layer);
      if (clone instanceof HTMLImageElement) await clone.decode().catch(() => undefined);

      const from = centre(origin);
      const to = centre(target);
      const dx = to.x - from.x;
      const dy = to.y - from.y;
      const scale = origin.width > 0 ? target.width / origin.width : 1;
      const soft = EXPERIENCE_SPRINGS[LOOKS[ctx.look].experience].soft;
      const flight = curveKeyframes(sampleCurve(springCurve(soft.config, FLIGHT_MS)), (v) => ({
        transform: `translate(${dx * v}px, ${dy * v}px) scale(${1 + (scale - 1) * v})`,
      }));
      const phases: Choreography[] = [];
      let accentAnimations: Animation[] = [];

      return {
        async cover() {
          const stageFades = stage.parts.map(
            (part): LayerAnimation => ({
              element: part,
              keyframes: [{ opacity: 1 }, { opacity: 0 }],
              timing: { duration: PEER_COVER_AT_MS, easing: "linear" },
            }),
          );
          const phase = choreograph(
            [{ element: layer, keyframes: flight, timing: { duration: FLIGHT_MS } }, ...stageFades],
            { hold: true },
          );
          phases.push(phase);
          accentAnimations = accent(clone, ctx);
          for (const animation of accentAnimations) animation.pause();
          const start = await phase.ready;
          for (const animation of accentAnimations) animation.startTime = start;
          // Covered when the stage has faded out. Without stage parts, a timer
          // from the shared start stands in (an animation with no visible
          // change would not run on the compositor).
          if (stageFades.length > 0) {
            await Promise.all(phase.animations.slice(1).map((animation) => animation.finished));
          } else {
            await new Promise((resolve) => setTimeout(resolve, Math.max(0, start + PEER_COVER_AT_MS - performance.now())));
          }
        },
        async reveal() {
          const phase = choreograph(
            [
              ...stage.parts.map(
                (part): LayerAnimation => ({
                  element: part,
                  keyframes: [
                    { opacity: 0, transform: `translateY(${STAGE_RISE_PX}px)` },
                    { opacity: 1, transform: "none" },
                  ],
                  timing: { duration: STAGE_IN_MS, easing: "cubic-bezier(.22,1,.36,1)" },
                }),
              ),
              {
                element: layer,
                keyframes: [{ opacity: 1 }, { opacity: 0 }],
                timing: { delay: CLONE_OUT_DELAY_MS, duration: CLONE_OUT_MS, easing: "linear" },
              },
            ],
            { hold: true },
          );
          phases.push(phase);
          await phase.finished;
        },
        dispose() {
          for (const phase of phases) phase.cancel();
          for (const animation of accentAnimations) animation.cancel();
          layer.remove();
        },
      };
    },
  };
}
