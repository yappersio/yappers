// Drawing on a watched screen (`drawModel.ts`, `drawStore.ts`): the Draw button of the screen's
// tile bar and the layer over its picture. Draw sends one request; the button says "Asked…" until
// the sharer answers. Once allowed, the pointer, a finger or a pen draws on the layer: this
// device's strokes show at once, the other viewers' come relayed by the sharer, and every stroke
// fades about three seconds after its last point. A no, an expiry or a revoke is a toast.

import { Pencil, PencilOff } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";

import {
  DRAW_FLUSH_MS,
  DRAW_WIDTH,
  StrokeBatcher,
  StrokeQueue,
  addBatch,
  containRect,
  drawButton,
  drawColor,
  framePoint,
  pruneStrokes,
  strokeAlpha,
  strokeKey,
  type Box,
  type ShownStroke,
} from "./drawModel";
import { draws, useViewerDraw } from "./drawStore";
import { mediaRegistry } from "./watchController";

const SCALE = 65_535;
/** This device's own strokes are keyed apart from every drawer's relayed ones. */
const OWN = "own";

/** Where the watched picture shows inside the layer, in the layer's own pixels. */
function frameBox(canvas: HTMLCanvasElement, mediaKey: string): Box {
  const rect = canvas.getBoundingClientRect();
  const size = mediaRegistry.getState(mediaKey).size;
  const box = { left: rect.left, top: rect.top, width: rect.width, height: rect.height };
  return size === null ? box : containRect(box, size.width, size.height);
}

function paint(canvas: HTMLCanvasElement, mediaKey: string, shown: Map<string, ShownStroke>, now: number) {
  const ratio = window.devicePixelRatio || 1;
  const rect = canvas.getBoundingClientRect();
  const width = Math.round(rect.width * ratio);
  const height = Math.round(rect.height * ratio);
  if (canvas.width !== width || canvas.height !== height) {
    canvas.width = width;
    canvas.height = height;
  }
  const context = canvas.getContext("2d");
  if (context === null) return;
  context.clearRect(0, 0, width, height);
  const frame = frameBox(canvas, mediaKey);
  const left = (frame.left - rect.left) * ratio;
  const top = (frame.top - rect.top) * ratio;
  const frameWidth = frame.width * ratio;
  const frameHeight = frame.height * ratio;
  context.lineCap = "round";
  context.lineJoin = "round";
  for (const stroke of shown.values()) {
    const points = stroke.points;
    if (points.length < 2) continue;
    context.globalAlpha = strokeAlpha(now - stroke.updated);
    context.strokeStyle = drawColor(stroke.color);
    context.lineWidth = Math.max(1, (stroke.width / 1000) * frameHeight);
    const x = (index: number) => left + ((points[index] ?? 0) / SCALE) * frameWidth;
    const y = (index: number) => top + ((points[index + 1] ?? 0) / SCALE) * frameHeight;
    context.beginPath();
    context.moveTo(x(0), y(0));
    for (let index = 2; index < points.length; index += 2) context.lineTo(x(index), y(index));
    if (points.length === 2) context.lineTo(x(0) + 0.1, y(0));
    context.stroke();
  }
  context.globalAlpha = 1;
}

/**
 * The Draw button and the drawing layer of the watched screen `mediaKey`; both `null` while the
 * tile is not the focused watched screen.
 */
export function useStreamDraw(mediaKey: string | null, active: boolean): {
  button: ReactNode;
  layer: ReactNode;
  drawing: boolean;
} {
  const text = useI18n().messages.screenShare;
  const key = active ? mediaKey : null;
  const draw = useViewerDraw(key);
  const [penOn, setPenOn] = useState(true);
  const [now, setNow] = useState(() => Date.now());
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const shown = useRef(new Map<string, ShownStroke>());
  const frame = useRef(0);
  const nextStroke = useRef(1);
  const pointer = useRef<{ id: number; batcher: StrokeBatcher; timer: number } | null>(null);

  // A new grant starts with the pen on.
  useEffect(() => {
    if (draw.status === "drawing") setPenOn(true);
  }, [draw.status]);

  // After a no, Draw comes back once the wait is over.
  useEffect(() => {
    if (draw.restUntil <= Date.now()) return undefined;
    const timer = window.setTimeout(() => setNow(Date.now()), draw.restUntil - Date.now());
    return () => window.clearTimeout(timer);
  }, [draw.restUntil]);

  // A no, an expiry or a revoke is told once.
  useEffect(() => {
    if (key === null || draw.refused === null) return;
    const title = draw.refused === "declined" ? text.drawDeclined
      : draw.refused === "expired" ? text.drawExpired : text.drawRevoked;
    toast.show({ tone: "info", title, owner: "screen-share", dedupeKey: `draw-${draw.refused}` });
    draws.refusalSeen(key);
  }, [key, draw.refused, text]);

  const schedule = () => {
    if (frame.current !== 0) return;
    frame.current = requestAnimationFrame(function step() {
      frame.current = 0;
      const canvas = canvasRef.current;
      const time = performance.now();
      const alive = pruneStrokes(shown.current, time);
      if (canvas !== null && key !== null) paint(canvas, key, shown.current, time);
      if (alive) schedule();
    });
  };

  // The other viewers' strokes, relayed by the sharer.
  useEffect(() => {
    if (key === null) return undefined;
    return draws.onRemoteStroke(key, (stroke) => {
      addBatch(shown.current, strokeKey(stroke.drawer, stroke.stroke), stroke, performance.now());
      schedule();
    });
    // `schedule` reads refs only.
  }, [key]);

  const queue = useRef<StrokeQueue | null>(null);
  useEffect(() => {
    if (key === null || draw.status !== "drawing") return;
    const strokes = new StrokeQueue((batch) => mediaRegistry.sendStroke(key, batch));
    queue.current = strokes;
    return () => {
      strokes.clear();
      queue.current = null;
    };
  }, [key, draw.status]);

  const flush = () => {
    const current = pointer.current;
    if (current === null || key === null) return;
    queue.current?.push(current.batcher.take());
    // A stroke cut off without its end must not lend its id to the next one.
    nextStroke.current = current.batcher.nextStroke;
  };

  const finish = (target: HTMLCanvasElement | null) => {
    const current = pointer.current;
    if (current === null) return;
    pointer.current = null;
    window.clearInterval(current.timer);
    current.batcher.end();
    queue.current?.push(current.batcher.take());
    nextStroke.current = current.batcher.nextStroke;
    if (target !== null && target.hasPointerCapture(current.id)) target.releasePointerCapture(current.id);
  };

  // A layer that goes away (the watch ended, drawing was taken back) leaves nothing running.
  const pen = key !== null && draw.status === "drawing" && penOn;
  useEffect(() => {
    if (pen) return undefined;
    finish(canvasRef.current);
    return undefined;
  }, [pen]);
  useEffect(() => () => {
    finish(canvasRef.current);
    if (frame.current !== 0) cancelAnimationFrame(frame.current);
    frame.current = 0;
    shown.current.clear();
  }, [key]);

  const addPoint = (target: HTMLCanvasElement, x: number, y: number) => {
    const current = pointer.current;
    if (current === null || key === null) return;
    const point = framePoint(x, y, frameBox(target, key));
    current.batcher.add(point);
    addBatch(shown.current, `${OWN}:${current.batcher.stroke}`,
      { color: draw.color, width: DRAW_WIDTH, points: point }, performance.now());
    schedule();
  };

  if (key === null) return { button: null, layer: null, drawing: false };

  const state = drawButton(draw, now);
  // A refusal (too soon after a no, the watch just ended) leaves Draw as it was.
  const ask = () => mediaRegistry.requestDraw(key).catch(() => undefined);
  const button = state.kind === "ask" ? (
    <HubIconButton size="sm" data-call-part="draw" label={text.draw}
      disabled={state.disabled} icon={<Pencil size={16} />} onClick={() => void ask()} />
  ) : state.kind === "asked" ? (
    <HubIconButton size="sm" data-call-part="draw" label={text.drawAsked} disabled
      icon={<Pencil size={16} />} onClick={() => undefined} />
  ) : (
    <HubIconButton size="sm" data-call-part="draw" pressed={penOn}
      label={penOn ? text.drawPenOn : text.drawPenOff}
      icon={penOn ? <PencilOff size={16} /> : <Pencil size={16} />}
      onClick={() => setPenOn((on) => !on)} />
  );

  const layer = (
    <canvas ref={canvasRef} className="call-tile-draw" data-part="draw-layer"
      data-pen={pen ? "" : undefined} aria-label={pen ? text.drawLayer : undefined}
      aria-hidden={pen ? undefined : true}
      onPointerDown={(event) => {
        if (!pen || pointer.current !== null || event.button > 0) return;
        event.preventDefault();
        event.stopPropagation();
        event.currentTarget.setPointerCapture(event.pointerId);
        const batcher = new StrokeBatcher(nextStroke.current);
        nextStroke.current = batcher.nextStroke;
        pointer.current = { id: event.pointerId, batcher, timer: window.setInterval(flush, DRAW_FLUSH_MS) };
        addPoint(event.currentTarget, event.clientX, event.clientY);
      }}
      onPointerMove={(event) => {
        if (pointer.current?.id !== event.pointerId) return;
        const samples = event.nativeEvent.getCoalescedEvents?.() ?? [];
        for (const sample of samples.length > 0 ? samples : [event.nativeEvent]) {
          addPoint(event.currentTarget, sample.clientX, sample.clientY);
        }
      }}
      onPointerUp={(event) => {
        if (pointer.current?.id === event.pointerId) finish(event.currentTarget);
      }}
      onPointerCancel={(event) => {
        if (pointer.current?.id === event.pointerId) finish(event.currentTarget);
      }}
      onLostPointerCapture={(event) => {
        if (pointer.current?.id === event.pointerId) finish(null);
      }}
    />
  );
  return { button, layer, drawing: pen };
}
