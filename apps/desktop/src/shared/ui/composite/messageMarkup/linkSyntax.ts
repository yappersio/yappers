// Web addresses inside message text (test round 1, T6): which stretch of a line is one, and what
// its host is. Only http, https and bare www addresses are links; the address that shows is always
// the one that was written (no masked links), and the one that opens is what the platform's URL
// parser makes of it. Nothing here opens anything: `messageBody/linkOpen` asks the reader first.

/** A longer address is not linked. */
const MAX_LINK_CHARS = 4_096;

/**
 * Ends an address past ASCII: white space, the punctuation of CJK and general text, and the
 * direction and invisible marks (general punctuation holds most; U+061C and U+FEFF are apart).
 */
const WIDE_STOP =
  /[\s\u{a0}\u{61c}\u{feff}\u{2000}-\u{206f}\u{3000}-\u{303f}\u{ff01}-\u{ff0f}\u{ff1a}-\u{ff20}\u{ff3b}-\u{ff40}\u{ff5b}-\u{ff65}]/u;
/** Characters that end a sentence, or close a piece of markup, when they end an address. */
const TRAILING = new Set([".", ",", ":", ";", "!", "?", "'", '"', "*", "_", "~", "|"]);
/** A character before an address that makes it part of something else (word, path, email). */
const BEFORE_BLOCKS = /[\p{L}\p{N}./@\\%=&?#+]$/u;
const SCHEME = /^https?:\/\//iu;
const WWW = /^www\./iu;
const WWW_HOST = /^www\.[\p{L}\p{N}-]+(?:\.[\p{L}\p{N}-]+)+$/iu;
/** The first character after `://`: a host starts with a letter, a digit or an IPv6 bracket. */
const HOST_START = /^[\p{L}\p{N}[]/u;

/** One address found in a line of text. */
export interface LinkMatch {
  /** The address's own text is `text.slice(start, end)`: what shows. */
  start: number;
  end: number;
  /** Where scanning goes on: `end`, or after the closing bracket of `<address>`. */
  next: number;
  /** The address that opens, always `http:` or `https:`. */
  href: string;
  /** False for `<address>`: the writer asked for no preview. */
  embeddable: boolean;
}

function isHttpUrl(url: URL): boolean {
  return (url.protocol === "http:" || url.protocol === "https:") && url.hostname !== "";
}

/** The address `raw` stands for, or null when it is not a web address the app may show. */
function resolve(raw: string): string | null {
  if (raw.length === 0 || raw.length > MAX_LINK_CHARS) return null;
  let candidate = raw;
  if (SCHEME.test(candidate)) {
    if (!HOST_START.test(candidate.replace(SCHEME, ""))) return null;
  } else {
    // A bare www address needs a dot after "www." ("www.what" is a word, not a site).
    const authority = candidate.split(/[/?#]/u, 1)[0] ?? "";
    if (!WWW.test(candidate) || !WWW_HOST.test(authority.replace(/:\d+$/u, ""))) return null;
    candidate = `https://${candidate}`;
  }
  try {
    const url = new URL(candidate);
    return isHttpUrl(url) ? url.href : null;
  } catch {
    return null;
  }
}

/** Whether the code point `point` ends an address. */
function stops(point: number): boolean {
  if (point < 0x80) {
    // Controls and space, then `"`, `<`, `>` and the backtick.
    return (
      point <= 0x20 ||
      point === 0x7f ||
      point === 0x22 ||
      point === 0x3c ||
      point === 0x3e ||
      point === 0x60
    );
  }
  return WIDE_STOP.test(String.fromCodePoint(point));
}

/** How far the address that starts at `start` reaches, before trailing punctuation is trimmed. */
function scanEnd(text: string, start: number): number {
  let index = start;
  while (index < text.length && index - start <= MAX_LINK_CHARS) {
    const character = text[index]!;
    // Two of the same markup mark in a row close a spoiler or a strike-through, not the address.
    if ((character === "|" || character === "~") && text[index + 1] === character) break;
    const point = text.codePointAt(index)!;
    if (stops(point)) break;
    index += point > 0xffff ? 2 : 1;
  }
  return index;
}

/** The end of the address once trailing punctuation and unmatched closing brackets are cut. */
function trimEnd(text: string, start: number, scanned: number): number {
  const opened = { ")": "(", "]": "[", "}": "{" } as const;
  const counts: Record<string, number> = {};
  for (let index = start; index < scanned; index += 1) {
    const character = text[index]!;
    if (character === "(" || character === "[" || character === "{" || character in opened) {
      counts[character] = (counts[character] ?? 0) + 1;
    }
  }
  let end = scanned;
  while (end > start) {
    const last = text[end - 1]!;
    if (TRAILING.has(last)) {
      end -= 1;
      continue;
    }
    if (!(last in opened)) break;
    // A closing bracket the address never opened belongs to the sentence around it.
    const closers = counts[last] ?? 0;
    if (closers <= (counts[opened[last as keyof typeof opened]] ?? 0)) break;
    counts[last] = closers - 1;
    end -= 1;
  }
  return end;
}

/**
 * The address that begins at `index` in `text`, or null. An address starts at `http://`,
 * `https://` or `www.` (any case) that no letter, digit or path character precedes, or inside
 * `<...>`, which also asks for no preview. Trailing punctuation and closing brackets that the
 * address does not open are not part of it, so a sentence's full stop and "(see https://a.b/c)"
 * link what they mean, while a Wikipedia address keeps its own brackets.
 */
export function matchLinkAt(text: string, index: number): LinkMatch | null {
  const first = text[index];
  if (first === "<") {
    const start = index + 1;
    if (!SCHEME.test(text.slice(start, start + 8)) && !WWW.test(text.slice(start, start + 4))) {
      return null;
    }
    const close = text.indexOf(">", start);
    if (close < 0 || close - start > MAX_LINK_CHARS) return null;
    const inside = text.slice(start, close);
    // White space and the direction and invisible marks that end a bare address are refused
    // here too: a mark inside would make the address shown differ from the one that opens.
    if (/[\s<]/u.test(inside) || WIDE_STOP.test(inside)) return null;
    const href = resolve(inside);
    return href === null ? null : { start, end: close, next: close + 1, href, embeddable: false };
  }
  if (first !== "h" && first !== "H" && first !== "w" && first !== "W") return null;
  const schemed = SCHEME.test(text.slice(index, index + 8));
  if (!schemed && !WWW.test(text.slice(index, index + 4))) return null;
  if (index > 0 && BEFORE_BLOCKS.test(text.slice(Math.max(0, index - 2), index))) return null;
  const end = trimEnd(text, index, scanEnd(text, index));
  const href = resolve(text.slice(index, end));
  return href === null ? null : { start: index, end, next: end, href, embeddable: true };
}

/** The parts of an address the reader is shown before it opens. */
export interface LinkFacts {
  /** The address that opens. */
  href: string;
  /** The site in ASCII, as the platform parses it: `xn--` labels for a non-ASCII name. */
  host: string;
  /** The site as it was written, lower case; a non-ASCII name stays itself. */
  hostShown: string;
  /** The written site has non-ASCII letters: it is shown with `host` beside it. */
  nonAscii: boolean;
  /** The address carries a user name or password before the site. */
  credentials: boolean;
  /** What is written before the site: the scheme and any credentials. */
  before: string;
  /** What is written after the site: its port, the path, the query. */
  after: string;
}

/** An address split round its host: what is written before it, the host, and what follows. */
function splitAddress(text: string): { before: string; host: string; after: string } {
  const schemeEnd = text.indexOf("://") + 3;
  let authorityEnd = schemeEnd;
  while (authorityEnd < text.length && !"/?#".includes(text[authorityEnd]!)) authorityEnd += 1;
  const at = text.slice(schemeEnd, authorityEnd).lastIndexOf("@");
  const hostStart = schemeEnd + at + 1;
  const hostAndPort = text.slice(hostStart, authorityEnd);
  let hostEnd = authorityEnd;
  if (hostAndPort.startsWith("[")) {
    const close = hostAndPort.indexOf("]");
    if (close >= 0) hostEnd = hostStart + close + 1;
  } else {
    const colon = hostAndPort.lastIndexOf(":");
    if (colon >= 0 && /^\d*$/u.test(hostAndPort.slice(colon + 1))) hostEnd = hostStart + colon;
  }
  return {
    before: text.slice(0, hostStart),
    host: text.slice(hostStart, hostEnd),
    after: text.slice(hostEnd),
  };
}

/**
 * What the confirmation shows of the address that opens `href`, written as `text`: the site
 * apart from the rest, in its ASCII form and, when it was written with other letters, as
 * written. Null when `href` is not a web address.
 */
export function linkFacts(text: string, href: string): LinkFacts | null {
  let url: URL;
  try {
    url = new URL(href);
  } catch {
    return null;
  }
  if (!isHttpUrl(url)) return null;
  // The written text counts only when it is this very address: a label is not an address.
  const written = text.includes("://") && resolve(text) === url.href ? text : url.href;
  const { before, host, after } = splitAddress(written);
  const hostShown = host.toLowerCase();
  const ascii = url.hostname.toLowerCase();
  const nonAscii = /[^\u0000-\u007f]/u.test(hostShown);
  return {
    href: url.href,
    host: ascii,
    hostShown: nonAscii ? hostShown : ascii,
    nonAscii,
    credentials: url.username !== "" || url.password !== "",
    before,
    after,
  };
}
