/**
 * The exact GIPHY media hosts the webview may load an image from. The Rust
 * wire validator (`hub_core::giphy::GIPHY_MEDIA_HOSTS`) and the CSP `img-src`
 * list are the same seven hosts; a drift test binds all three.
 */
export const GIPHY_MEDIA_HOSTS = [
  "media.giphy.com",
  "media0.giphy.com",
  "media1.giphy.com",
  "media2.giphy.com",
  "media3.giphy.com",
  "media4.giphy.com",
  "i.giphy.com",
] as const;

export type GiphyMediaKind = "animated" | "still";

const SEGMENT = /^[A-Za-z0-9._-]{1,128}$/u;
const FILE = /^([A-Za-z0-9._-]{1,64})\.([A-Za-z0-9]+)$/u;

function fileAllowed(file: string, kind: GiphyMediaKind): boolean {
  const match = FILE.exec(file);
  if (match === null) return false;
  const extension = match[2].toLowerCase();
  return kind === "animated"
    ? extension === "gif" || extension === "webp"
    : ["gif", "webp", "png", "jpg", "jpeg"].includes(extension);
}

/** GIPHY's API now answers `/media/v1.<token>/<id>/<file>`; the token is a per-request tracking id. */
const TRACKING_SEGMENT = /^v1\.[A-Za-z0-9_-]{1,512}$/u;

/**
 * The classic `/media/<id>/<file>` path the same rendition is served at: the tracking segment is
 * dropped, as the query is, so what is sent and loaded carries no request id and every receiver's
 * validator (the three-segment wire grammar) accepts it.
 */
function withoutTrackingSegment(pathname: string): string {
  const segments = pathname.split("/");
  if (segments.length === 5 && segments[0] === "" && segments[1] === "media"
    && TRACKING_SEGMENT.test(segments[2])) {
    return ["", "media", segments[3], segments[4]].join("/");
  }
  return pathname;
}

function pathAllowed(host: string, pathname: string, kind: GiphyMediaKind): boolean {
  if (/%|\\/u.test(pathname)) return false;
  const segments = pathname.split("/").slice(1);
  if (segments.length === 0 || segments.some((segment) => segment === "")) return false;
  if (host === "i.giphy.com" && segments.length === 1) return fileAllowed(segments[0], kind);
  if (segments.length === 3 && segments[0] === "media") {
    return SEGMENT.test(segments[1]) && !["." , ".."].includes(segments[1])
      && fileAllowed(segments[2], kind);
  }
  return false;
}

/**
 * The canonical GIPHY rendition URL, or null. The Rust validator is the wire
 * authority; this check runs before a string ever reaches an `<img src>`.
 * A query or fragment is stripped before the check, as authoring does.
 */
export function giphyMediaUrl(value: string, kind: GiphyMediaKind = "animated"): string | null {
  const bare = value.split(/[?#]/u, 1)[0] ?? "";
  if (bare.includes("\\")) return null;
  // One canonical form: no explicit port, not even the scheme's default,
  // which `URL` would otherwise hide.
  const authority = bare.slice("https://".length).split("/", 1)[0] ?? "";
  if (authority.includes(":")) return null;
  let parsed: URL;
  try {
    parsed = new URL(bare);
  } catch {
    return null;
  }
  if (parsed.protocol !== "https:" || parsed.username !== "" || parsed.password !== ""
    || parsed.port !== "" || parsed.search !== "" || parsed.hash !== "") return null;
  const host = parsed.hostname.toLowerCase();
  if (!(GIPHY_MEDIA_HOSTS as readonly string[]).includes(host)) return null;
  const pathname = withoutTrackingSegment(parsed.pathname);
  if (!pathAllowed(host, pathname, kind)) return null;
  return `https://${host}${pathname}`;
}
