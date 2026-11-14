// Which of a message's addresses get an embed under the text (test round 1, T16), and what each
// shows. Pure: it reads the address alone and never fetches anything.
//  - An image address (by its file extension) shows the image, fetched by the backend under its
//    size and type rules (`fetchLinkImage`); the fetch's own content-type check has the last word.
//  - A YouTube address (watch, youtu.be or shorts) shows a card that plays the video in the
//    privacy-enhanced player once pressed.
//  - Additional providers use fixed-origin sandboxed frames after a press.
//  - A trusted page in the catalogue (x.com, GitHub, ...) gets a title-and-poster card from the
//    host's bounded Open Graph fetch, only while previews are on.
//  - A direct .mp4, .webm, .mp3 or .ogg address fetches bounded bytes after a press.
// An address in angle brackets asks for no embed, one inside a spoiler or code is never here, and
// a message gets at most `MAX_EMBEDS`, each address once.

import type { LinkNode } from "../../shared/ui/composite/messageMarkup/markupText";

/** At most this many embeds under one message. */
export const MAX_EMBEDS = 3;

/** The formats `fetch_link_image` answers with. */
const IMAGE_EXTENSIONS: ReadonlySet<string> = new Set(["png", "jpg", "jpeg", "gif", "webp"]);
const VIDEO_EXTENSIONS: ReadonlySet<string> = new Set(["mp4", "webm"]);
const AUDIO_EXTENSIONS: ReadonlySet<string> = new Set(["mp3", "ogg"]);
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
  | { kind: "video"; href: string; fileName: string; host: string }
  | { kind: "audio"; href: string; fileName: string; host: string }
  | { kind: "provider"; href: string; provider: LinkProvider; resource: string }
  | { kind: "link"; href: string; site: string };

export type LinkProvider = "vimeo" | "twitch" | "soundcloud" | "spotify" | "streamable" | "dailymotion";
export type FramePlan = Extract<EmbedPlan, { kind: "youtube" | "provider" }>;
export type DirectMediaPlan = Extract<EmbedPlan, { kind: "video" | "audio" }>;

interface ProviderDefinition {
  label: string;
  glyph: string;
  frameOrigins: readonly string[];
  hosts: readonly string[];
  path: RegExp;
}

/**
 * The catalogue of trusted pages that gets a title-and-poster card from Open
 * Graph (0.0.1 test #147), with the short site name the card shows. The host
 * fetches only these; every other site stays a plain link.
 */
const LINK_PREVIEW_SITES: Readonly<Record<string, string>> = {
  "x.com": "X",
  "www.x.com": "X",
  "twitter.com": "X",
  "www.twitter.com": "X",
  "mobile.twitter.com": "X",
  "github.com": "GitHub",
  "www.github.com": "GitHub",
  "reddit.com": "Reddit",
  "www.reddit.com": "Reddit",
  "old.reddit.com": "Reddit",
  "stackoverflow.com": "Stack Overflow",
  "www.stackoverflow.com": "Stack Overflow",
  "news.ycombinator.com": "Hacker News",
  "bsky.app": "Bluesky",
  "wikipedia.org": "Wikipedia",
};

/** The card's site name for `url`, or null outside the catalogue. */
function previewSite(url: URL): string | null {
  const host = url.hostname;
  if (LINK_PREVIEW_SITES[host] !== undefined) return LINK_PREVIEW_SITES[host];
  return host === "wikipedia.org" || host.endsWith(".wikipedia.org") ? "Wikipedia" : null;
}

/** Only these provider pages may be mounted; no provider script enters the app's document. */
export const LINK_PROVIDERS: Readonly<Record<LinkProvider, ProviderDefinition>> = {
  vimeo: { label: "Vimeo", glyph: "V", frameOrigins: ["https://player.vimeo.com"],
    hosts: ["vimeo.com", "www.vimeo.com"], path: /^\/(?:channels\/[^/]+\/)?(\d{1,20})\/?$/u },
  twitch: { label: "Twitch", glyph: "T", frameOrigins: ["https://player.twitch.tv", "https://clips.twitch.tv"],
    hosts: ["twitch.tv", "www.twitch.tv", "clips.twitch.tv"], path: /^\/(?:videos\/)?([A-Za-z0-9_-]{1,100})\/?$/u },
  soundcloud: { label: "SoundCloud", glyph: "SC", frameOrigins: ["https://w.soundcloud.com"],
    hosts: ["soundcloud.com", "www.soundcloud.com"], path: /^\/[^/]+\/[^/]+\/?$/u },
  spotify: { label: "Spotify", glyph: "S", frameOrigins: ["https://open.spotify.com"],
    hosts: ["open.spotify.com"], path: /^\/(?:intl-[a-z]{2}\/)?((?:track|album|playlist|episode|show)\/[A-Za-z0-9]{22})\/?$/u },
  streamable: { label: "Streamable", glyph: "S", frameOrigins: ["https://streamable.com"],
    hosts: ["streamable.com", "www.streamable.com"], path: /^\/([A-Za-z0-9]{1,20})\/?$/u },
  dailymotion: { label: "Dailymotion", glyph: "d", frameOrigins: ["https://www.dailymotion.com"],
    hosts: ["dailymotion.com", "www.dailymotion.com", "dai.ly"], path: /^\/(?:video\/)?([A-Za-z0-9]{1,20})(?:_[^/]*)?\/?$/u },
};

export function frameProvider(plan: FramePlan): { label: string; glyph: string } {
  return plan.kind === "youtube" ? { label: "YouTube", glyph: "YT" } : LINK_PROVIDERS[plan.provider];
}

/** Native custom-scheme and insecure non-local origins cannot meet Twitch's parent requirement. */
export function twitchParent(origin: string): string | null {
  try {
    const url = new URL(origin);
    if (url.protocol === "https:" || (url.protocol === "http:" &&
      (url.hostname === "localhost" || url.hostname === "127.0.0.1"))) return url.hostname;
  } catch { /* An opaque origin has no parent hostname. */ }
  return null;
}

export function providerEmbedUrl(plan: FramePlan, origin: string): string | null {
  if (plan.kind === "youtube") return youtubeEmbedUrl(plan);
  const resource = encodeURIComponent(plan.resource);
  switch (plan.provider) {
    case "vimeo": return `https://player.vimeo.com/video/${resource}?autoplay=1`;
    case "twitch": {
      const parent = twitchParent(origin);
      if (parent === null) return null;
      const [kind, id] = plan.resource.split(":");
      return kind === "clip"
        ? `https://clips.twitch.tv/embed?clip=${encodeURIComponent(id)}&parent=${parent}&autoplay=true`
        : `https://player.twitch.tv/?${kind}=${encodeURIComponent(id)}&parent=${parent}&autoplay=true`;
    }
    case "soundcloud": return `https://w.soundcloud.com/player/?url=${resource}&auto_play=true`;
    // Spotify's isolated embed has no supported autoplay query. Its own Play remains available.
    case "spotify": return `https://open.spotify.com/embed/${plan.resource}`;
    case "streamable": return `https://streamable.com/e/${resource}?autoplay=1`;
    case "dailymotion": return `https://www.dailymotion.com/embed/video/${resource}?autoplay=1`;
  }
}

function providerEmbed(url: URL): EmbedPlan | null {
  for (const [provider, definition] of Object.entries(LINK_PROVIDERS)) {
    if (!definition.hosts.includes(url.hostname)) continue;
    const match = definition.path.exec(url.pathname);
    if (match === null) return null;
    let resource = match[1] ?? "";
    if (provider === "soundcloud") resource = `https://soundcloud.com${url.pathname}`;
    if (provider === "twitch") {
      const kind = url.hostname === "clips.twitch.tv" ? "clip" :
        url.pathname.startsWith("/videos/") ? "video" : "channel";
      if (kind === "video" && !/^\d+$/u.test(resource)) return null;
      if (kind === "channel" && !/^[A-Za-z0-9_]{1,25}$/u.test(resource)) return null;
      resource = `${kind}:${resource}`;
    }
    if (provider === "dailymotion" && url.hostname !== "dai.ly" &&
      !url.pathname.startsWith("/video/")) return null;
    return { kind: "provider", href: url.href, provider: provider as LinkProvider, resource };
  }
  return null;
}

/**
 * YouTube's origin in `frame-src` in `tauri.conf.json`: its
 * privacy-enhanced player, which sets no cookie until the video plays.
 */
export const YOUTUBE_EMBED_ORIGIN = "https://www.youtube-nocookie.com";
export const LINK_FRAME_ORIGINS = [YOUTUBE_EMBED_ORIGIN,
  ...Object.values(LINK_PROVIDERS).flatMap((provider) => provider.frameOrigins)];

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
    case "link_previews_off":
    case "link_preview_rate_limited":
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
  if (url.username !== "" || url.password !== "" || url.port !== "") return null;
  const youtube = youtubeEmbed(url);
  if (youtube !== null) return youtube;
  const provider = providerEmbed(url);
  if (provider !== null) return provider;
  const extension = extensionOf(url);
  if (IMAGE_EXTENSIONS.has(extension)) {
    return { kind: "image", href: url.href, fileName: embedFileName(url) };
  }
  if (VIDEO_EXTENSIONS.has(extension)) {
    return { kind: "video", href: url.href, fileName: embedFileName(url), host: url.hostname };
  }
  if (AUDIO_EXTENSIONS.has(extension)) {
    return { kind: "audio", href: url.href, fileName: embedFileName(url), host: url.hostname };
  }
  // A trusted page gets a title-and-poster card; the host fetches it only in
  // standard mode with previews on.
  const site = url.protocol === "https:" ? previewSite(url) : null;
  if (site !== null) return { kind: "link", href: url.href, site };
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
