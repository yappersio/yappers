// Which of a message's addresses get an embed under the text (test round 1, T16), and what each
// shows. Pure: it reads the address alone and never fetches anything.
//  - An image address (by its file extension) shows the image, fetched by the backend under its
//    size and type rules (`fetchLinkImage`); the fetch's own content-type check has the last word.
//  - A YouTube address (watch, youtu.be or shorts) shows a card that plays the video in the
//    privacy-enhanced player once pressed.
//  - A direct .mp4 or .webm address shows a card that opens it in the browser.
// An address in angle brackets asks for no embed, one inside a spoiler or code is never here, and
// a message gets at most `MAX_EMBEDS`, each address once.

import type { LinkNode } from "../../shared/ui/composite/messageMarkup/markupText";

/** At most this many embeds under one message. */
export const MAX_EMBEDS = 3;

/** The formats `fetch_link_image` answers with. */
const IMAGE_EXTENSIONS: ReadonlySet<string> = new Set(["png", "jpg", "jpeg", "gif", "webp"]);
const VIDEO_EXTENSIONS: ReadonlySet<string> = new Set(["mp4", "webm"]);
const YOUTUBE_HOSTS: ReadonlySet<string> = new Set([
  "youtube.com",
  "www.youtube.com",
  "m.youtube.com",
  "youtu.be",
  "www.youtu.be",
]);
const VIDEO_ID = /^[A-Za-z0-9_-]{11}$/u;
/** A start time is at most this many seconds; a longer one is not a start. */
const MAX_START_SECONDS = 43_200;
const MAX_FILE_NAME_CHARS = 120;

export type EmbedPlan =
  | { kind: "image"; href: string; fileName: string }
  | { kind: "youtube"; href: string; videoId: string; start: number | null }
  | { kind: "video"; href: string; fileName: string; host: string };

/**
 * The one origin a frame of the app may load (`frame-src` in `tauri.conf.json`): YouTube's
 * privacy-enhanced player, which sets no cookie until the video plays.
 */
export const YOUTUBE_EMBED_ORIGIN = "https://www.youtube-nocookie.com";

/** The address of the player for a YouTube embed; it starts playing, since it loads on a press. */
export function youtubeEmbedUrl(plan: Extract<EmbedPlan, { kind: "youtube" }>): string {
  const start = plan.start === null ? "" : `&start=${plan.start}`;
  return `${YOUTUBE_EMBED_ORIGIN}/embed/${plan.videoId}?autoplay=1&rel=0&playsinline=1${start}`;
}

/**
 * What an image embed says when its image did not load: the note, and whether trying again may
 * help.
 */
export interface ImageFailure {
  note: "unavailable" | "tooLarge" | "failed";
  retry: boolean;
}

/**
 * How a failed image fetch (`fetchLinkImage`'s error code) reads, or null for the ones that say
 * nothing: an address that is not an image, a local address, or one that is no address had no
 * embed to show, and the link in the text is all there is.
 */
export function imageFailure(code: string): ImageFailure | null {
  switch (code) {
    case "link_image_not_an_image":
    case "link_image_private_address":
    case "link_image_invalid_url":
      return null;
    case "link_image_too_large":
      return { note: "tooLarge", retry: false };
    case "link_image_too_many_redirects":
      return { note: "failed", retry: false };
    default:
      return { note: "unavailable", retry: true };
  }
}

/** The last part of the address's path, decoded, or its host when it has none. */
export function embedFileName(url: URL): string {
  const last = url.pathname.split("/").filter((part) => part !== "").pop() ?? "";
  let name = last;
  try {
    name = decodeURIComponent(last);
  } catch {
    // A name that is not valid percent-encoding is shown as written.
  }
  const clean = name.replace(/[\u0000-\u001f\u007f\u202a-\u202e\u2066-\u2069]/gu, "").trim();
  return (clean === "" ? url.hostname : clean).slice(0, MAX_FILE_NAME_CHARS);
}

function extensionOf(url: URL): string {
  const last = url.pathname.split("/").pop() ?? "";
  const dot = last.lastIndexOf(".");
  return dot < 0 ? "" : last.slice(dot + 1).toLowerCase();
}

/** A "t" parameter as seconds: "90", "90s" or "1h2m3s"; null for anything else. */
export function youtubeStart(value: string | null): number | null {
  if (value === null) return null;
  const parts = /^(?:(\d+)h)?(?:(\d+)m)?(?:(\d+)s?)?$/u.exec(value);
  if (parts === null) return null;
  const [, hours, minutes, plain] = parts;
  if (hours === undefined && minutes === undefined && plain === undefined) return null;
  const seconds = Number(hours ?? 0) * 3_600 + Number(minutes ?? 0) * 60 + Number(plain ?? 0);
  return seconds > 0 && seconds <= MAX_START_SECONDS ? seconds : null;
}

function youtubeEmbed(url: URL): EmbedPlan | null {
  if (!YOUTUBE_HOSTS.has(url.hostname)) return null;
  let id: string | null = null;
  if (url.hostname.endsWith("youtu.be")) {
    id = url.pathname.split("/")[1] ?? null;
  } else if (url.pathname === "/watch") {
    id = url.searchParams.get("v");
  } else if (url.pathname.startsWith("/shorts/")) {
    id = url.pathname.split("/")[2] ?? null;
  }
  if (id === null || !VIDEO_ID.test(id)) return null;
  const start = youtubeStart(url.searchParams.get("t") ?? url.searchParams.get("start"));
  return { kind: "youtube", href: url.href, videoId: id, start };
}

/** The embed an address asks for, or null. */
export function embedFor(href: string): EmbedPlan | null {
  let url: URL;
  try {
    url = new URL(href);
  } catch {
    return null;
  }
  if (url.protocol !== "http:" && url.protocol !== "https:") return null;
  const youtube = youtubeEmbed(url);
  if (youtube !== null) return youtube;
  const extension = extensionOf(url);
  if (IMAGE_EXTENSIONS.has(extension)) {
    return { kind: "image", href: url.href, fileName: embedFileName(url) };
  }
  if (VIDEO_EXTENSIONS.has(extension)) {
    return { kind: "video", href: url.href, fileName: embedFileName(url), host: url.hostname };
  }
  return null;
}

/** The embeds of a message's addresses, in order (see the top of this file). */
export function planEmbeds(links: readonly LinkNode[]): EmbedPlan[] {
  const plans: EmbedPlan[] = [];
  for (const link of links) {
    if (!link.embeddable) continue;
    const plan = embedFor(link.href);
    if (plan === null || plans.some((held) => held.href === plan.href)) continue;
    plans.push(plan);
    if (plans.length === MAX_EMBEDS) break;
  }
  return plans;
}
