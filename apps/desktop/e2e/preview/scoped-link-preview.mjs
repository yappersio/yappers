// Link previews for the preview backend (test round 1, wave 4): the Space join preview
// (`scoped_preview_join`, T7/T8), the safe image fetch (`fetch_link_image`, T16) and the opener
// plugin (`plugin:opener|open_url`, T6). No network is touched.
//
// A link's fate is read from a marker in its text, so a fixture message picks the state it wants
// its card to show: `OPEN` (the default), `MEMBER` (the local account is in the Space), `EXPIRED`,
// `REVOKED`, `NOTFORYOU`, `INVALID`, `UNREACHABLE`, `FULL` (3,000 members), `FROMGRANT` (joiners
// hold only from their grant); a link with `SLOW` in it answers after two
// seconds. An image address is answered with a generated picture; `broken`, `toolarge`, `notimage`
// and `private` in it refuse with the backend's own codes, `wide` and `tall` change its shape, and
// `slow` holds it for two seconds. `preview_opened_urls` lists what the opener was asked to open
// (a page under test reads it; nothing leaves the page).

import { hexId } from "./ids.mjs";
import { previewPng, previewFileBytes } from "./preview-files.mjs";

const SLOW_MS = 2_000;
const TEXT = new TextEncoder();

/** The Spaces the marked links lead to: the name, its counts and who invited. */
const OPEN_DETAILS = {
  spaceName: "Kamakura Day Trip",
  memberCount: 12,
  onlineCount: 4,
  inviterName: "Aiko Tanaka",
  admission: "invite",
  expiresAtMs: null,
  historyPolicy: "all",
};

function toBuffer(bytes) {
  return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
}

/** `fetch_link_image`'s raw answer: one byte of the type's length, the type in ASCII, then the image. */
function imageAnswer(contentType, image) {
  const type = TEXT.encode(contentType);
  const out = new Uint8Array(1 + type.length + image.length);
  out[0] = type.length;
  out.set(type, 1);
  out.set(image, 1 + type.length);
  return toBuffer(out);
}

export function linkPreviewHandlers(context) {
  const opened = [];

  function later(value, ms) {
    return new Promise((resolve) => {
      const wait = context.later ?? ((callback, delay) => setTimeout(callback, delay));
      wait(() => resolve(value), ms);
    });
  }

  function joinPreview(link, userAsked) {
    const kind = link.startsWith("yapjoin1:") || link.includes("join?link=yapjoin1") ? "join" : "invite";
    const raw = link.startsWith("yappers://") ? link.slice(link.indexOf("link=") + 5) : link;
    const spaceId = hexId(`preview:invite:${raw}`);
    const linked = { spaceId, linkKind: kind, linkText: raw };
    const marker = (name) => raw.toUpperCase().includes(name);
    if (marker("INVALID")) {
      return { status: "invalid", spaceId: null, linkKind: null, linkText: null, hintedName: null, details: null };
    }
    // A link to a private address dials nothing until the reader asks for its preview (M-06).
    if (marker("NEEDSCLICK") && !userAsked) {
      return { status: "needsClick", ...linked, hintedName: "Secret Garden", details: null };
    }
    if (marker("UNREACHABLE")) {
      return { status: "unreachable", ...linked, hintedName: "Film Photography Club", details: null };
    }
    if (marker("EXPIRED")) return { status: "expired", ...linked, hintedName: "Night Owls", details: null };
    if (marker("REVOKED")) return { status: "revoked", ...linked, hintedName: "Book Club", details: null };
    if (marker("NOTFORYOU")) return { status: "notForYou", ...linked, hintedName: null, details: null };
    if (marker("MEMBER")) {
      return {
        status: "alreadyMember",
        ...linked,
        spaceId: context.state.spaces[0]?.spaceId ?? spaceId,
        hintedName: null,
        details: { ...OPEN_DETAILS, spaceName: "Tokyo Crew", memberCount: marker("MEMBERFULL") ? 3_000 : 7, onlineCount: 3, inviterName: null },
      };
    }
    return {
      status: "open",
      ...linked,
      hintedName: "Kamakura Day Trip",
      details: {
        ...OPEN_DETAILS,
        memberCount: (marker("FULL") && !marker("RACEFULL") && !marker("RACEREMOTEFULL") && !marker("PENDINGFULL")) || context.state.refusedFullLinks?.has(raw)
          ? 3_000 : OPEN_DETAILS.memberCount,
        inviterName: kind === "join" ? "Kenji Sato" : "Aiko Tanaka",
        admission: kind === "join" ? "approval" : "invite",
        expiresAtMs: kind === "invite" ? Date.now() + 2 * 24 * 3_600_000 + 3_600_000 : null,
        historyPolicy: marker("FROMGRANT") ? "fromGrant" : "all",
      },
    };
  }

  return {
    async scoped_preview_join(args) {
      if (typeof args.linkOrCode !== "string" || args.linkOrCode.length === 0) {
        throw { code: "scoped_invalid_input" };
      }
      // The `network-starting` world (C27): nothing is read before the network runs.
      if (context.world?.networkStarting) throw { code: "scoped_network_unavailable" };
      const answer = joinPreview(args.linkOrCode, args.userAsked === true);
      return args.linkOrCode.toUpperCase().includes("SLOW") ? later(answer, SLOW_MS) : answer;
    },

    // Preview answers are synthetic; native tests prove transport cancellation.
    cancel_link_image() {},

    async fetch_link_image(args) {
      const url = String(args.url ?? "");
      const lower = url.toLowerCase();
      if (lower.includes("private")) throw { code: "link_image_private_address" };
      if (lower.includes("broken")) throw { code: "link_image_unavailable" };
      if (lower.includes("toolarge")) throw { code: "link_image_too_large" };
      if (lower.includes("notimage")) throw { code: "link_image_not_an_image" };
      const name = decodeURIComponent(new URL(url).pathname.split("/").pop() ?? "image.png");
      const [width, height] = lower.includes("wide") ? [640, 220] : lower.includes("tall") ? [240, 420] : [480, 300];
      const answer = imageAnswer("image/png", previewPng(name, width, height));
      return lower.includes("slow") ? later(answer, SLOW_MS) : answer;
    },

    // The preview plays a Windows desktop: YouTube plays in its embedded player, never in a window
    // of its own (that is macOS, `link_video_window.rs`).
    link_video_window_supported() {
      return false;
    },

    async fetch_link_metadata(args) {
      const url = new URL(String(args.url ?? ""));
      if (url.href.includes("broken")) throw { code: "link_image_unavailable" };
      const answer = { title: "Kamakura route: a day by the sea",
        thumbnailUrl: "https://images.example.com/link-player-poster-wide.png" };
      return url.href.includes("slow") ? later(answer, SLOW_MS) : answer;
    },

    async fetch_link_media(args) {
      const url = new URL(String(args.url ?? ""));
      if (url.href.includes("toolarge")) throw { code: "link_image_too_large" };
      if (url.href.includes("private")) throw { code: "link_image_private_address" };
      if (url.href.includes("broken")) throw { code: "link_image_unavailable" };
      // Existing offline preview audio fixture; video deliberately exercises the decode fallback.
      const audio = /\.(mp3|ogg)$/iu.test(url.pathname);
      const bytes = audio ? new Uint8Array(previewFileBytes("link-player.mp3")) : new Uint8Array([0, 0, 0, 0]);
      const answer = imageAnswer(audio ? "audio/mpeg" : "video/mp4", bytes);
      return url.href.includes("slow") ? later(answer, SLOW_MS) : answer;
    },

    "plugin:opener|open_url"(args) {
      opened.push(String(args.url ?? ""));
      return null;
    },

    preview_opened_urls() {
      return [...opened];
    },
  };
}
