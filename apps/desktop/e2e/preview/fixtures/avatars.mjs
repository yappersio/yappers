// Tiny generated SVG Space avatars: a full-bleed square two-stop gradient
// with a glyph, handed to the app as the base64 image
// `scoped_space_avatar_image` answers. The tile that shows it does the
// rounding, so square and round tiles alike get no slivers or baked marks.

const AVATAR_PIXELS = 128;

export function avatarSvg({ from, to, glyph }) {
  return [
    `<svg xmlns="http://www.w3.org/2000/svg" width="${AVATAR_PIXELS}" height="${AVATAR_PIXELS}" viewBox="0 0 128 128">`,
    "<defs><linearGradient id=\"g\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\">",
    `<stop offset="0" stop-color="${from}"/><stop offset="1" stop-color="${to}"/>`,
    "</linearGradient></defs>",
    "<rect width=\"128\" height=\"128\" fill=\"url(#g)\"/>",
    "<text x=\"64\" y=\"78\" text-anchor=\"middle\" font-family=\"Segoe UI, Arial, sans-serif\"",
    ` font-size="44" font-weight="700" fill="#ffffff">${glyph}</text>`,
    "</svg>",
  ].join("");
}

/** The avatar image as `scoped_space_avatar_image` answers it. */
export function avatarImage(spec) {
  return {
    mediaType: "image/svg+xml",
    pixelWidth: AVATAR_PIXELS,
    pixelHeight: AVATAR_PIXELS,
    dataBase64: btoa(avatarSvg(spec)),
  };
}

/** The media type an uploaded avatar's leading base64 bytes name. */
export function sniffAvatarMediaType(base64) {
  if (base64.startsWith("iVBOR")) return "image/png";
  if (base64.startsWith("/9j/")) return "image/jpeg";
  if (base64.startsWith("R0lGOD")) return "image/gif";
  if (base64.startsWith("UklGR")) return "image/webp";
  if (base64.startsWith("PHN2Zy") || base64.startsWith("PD94")) return "image/svg+xml";
  return "image/png";
}
