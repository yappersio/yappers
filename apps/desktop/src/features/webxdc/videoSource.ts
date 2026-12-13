import { embedFor, VIDEO_WRAPPER_ORIGIN } from "../messageBody/embedModel";

const answers = new WeakMap<object, boolean>();

export function answerVideoAccess(session: object, allow: boolean) {
  answers.set(session, allow);
}

export function videoAccess(session: object, privateMode: boolean, entryNotice: boolean): "ask" | "allow" | "deny" {
  if (!privateMode && entryNotice) return "allow";
  const answer = answers.get(session);
  return answer === undefined ? "ask" : answer ? "allow" : "deny";
}

export type VideoKind = "youtube" | "vimeo" | "twitch" | "clip" | "direct";
export interface VideoSource { kind: VideoKind; source: string }

/** A provider id or an HTTPS media resource. Never pass a supplied URL to iframe.src. */
export function videoSource(input: string): VideoSource | null {
  if (!/^https:\/\//i.test(input) || /[\s\\\u0000-\u001f\u007f]/u.test(input) ||
      new TextEncoder().encode(input).length > 2048) return null;
  let url: URL;
  try { url = new URL(input); } catch { return null; }
  if (url.protocol !== "https:" || url.username || url.password || url.port) return null;
  const plan = embedFor(url.href);
  if (plan?.kind === "youtube") return { kind: "youtube", source: plan.videoId };
  if (plan?.kind === "provider" && plan.provider === "vimeo") return { kind: "vimeo", source: plan.resource };
  if (plan?.kind === "provider" && plan.provider === "twitch") {
    const [type, source] = plan.resource.split(":");
    if (type === "video" && /^\d{1,20}$/u.test(source)) return { kind: "twitch", source };
    if (type === "clip") return { kind: "clip", source };
  }
  if (/^(?:www\.)?twitch\.tv$/u.test(url.hostname)) {
    const clip = /^\/[a-z0-9_]{1,25}\/clip\/([a-z0-9_-]{1,100})\/?$/iu.exec(url.pathname);
    if (clip) return { kind: "clip", source: clip[1] };
  }
  if (plan || !/\.(mp4|webm)$/iu.test(url.pathname) ||
      !/^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/iu.test(url.hostname) ||
      /\.(?:local|internal|localhost|lan|home|arpa|onion)$/iu.test(url.hostname)) return null;
  url.hash = "";
  return { kind: "direct", source: url.href };
}

export function wrapperUrl(kind: VideoKind): string {
  return VIDEO_WRAPPER_ORIGIN + "/embed/video/?p=watch&kind=" + kind;
}

export type VideoPhase = "ready" | "playing" | "paused" | "ended" | "blocked" | "unavailable" | "invalid" | "denied";
export interface VideoState {
  phase: VideoPhase; position: number; duration: number; rate: number; seekable: boolean; adjustable: boolean;
}

export function videoObservation(event: MessageEvent, frame: Window | null): VideoState | null {
  if (!frame || event.origin !== VIDEO_WRAPPER_ORIGIN || event.source !== frame) return null;
  const value = event.data;
  if (value?.type !== "watch-state") return null;
  const { phase, position, duration, rate, seekable, adjustable } = value;
  if (!["ready", "playing", "paused", "ended", "blocked", "unavailable"].includes(phase) ||
      !Number.isFinite(position) || position < 0 || position > 604800 ||
      !Number.isFinite(duration) || duration < 0 || duration > 604800 ||
      !Number.isFinite(rate) || rate < 0.25 || rate > 4 ||
      typeof seekable !== "boolean" || typeof adjustable !== "boolean") return null;
  return { phase, position, duration, rate, seekable, adjustable };
}
