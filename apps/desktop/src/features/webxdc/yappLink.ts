// The Yapp add link (frozen at the 0.0.2 tag; `docs/design/yapps-add-link.md`):
//
//   yappers://yapps/add?src=<percent-encoded https URL>
//
// `src` names an update document (`*.update.json`) or a bundle (`*.xdc`) on yappers.io below
// /yapps/ -- the signed catalog's own asset rule, which the host applies again before any request
// (`webxdc_catalog/link.rs`). Pure, so the deep-link parser and its tests share it.

export const YAPP_LINK_MAX_SRC = 2_048;
const HOST = "yappers.io";
const PREFIX = "/yapps/";

/** The `src` of an add link when it is one the host would fetch, else null. */
export function yappLinkSource(src: string): string | null {
  if (src.length === 0 || src.length > YAPP_LINK_MAX_SRC || /[\u0000-\u001f\u007f\s]/u.test(src)) return null;
  let url: URL;
  try {
    url = new URL(src);
  } catch {
    return null;
  }
  const valid = url.protocol === "https:"
    && url.hostname === HOST
    && url.port === ""
    && url.username === ""
    && url.password === ""
    && url.search === ""
    && url.hash === ""
    && !src.includes("#")
    && !src.includes("?")
    && url.pathname.startsWith(PREFIX)
    && url.pathname.length > PREFIX.length
    && (url.pathname.endsWith(".update.json") || url.pathname.endsWith(".xdc"));
  return valid ? src : null;
}

/** The add link for `src` (what the site emits). */
export function yappAddLink(src: string): string {
  return `yappers://yapps/add?src=${encodeURIComponent(src)}`;
}
