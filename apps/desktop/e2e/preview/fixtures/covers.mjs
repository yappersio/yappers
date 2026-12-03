// Generated Space banners and channel covers: a 1600 x 400 SVG (two-stop gradient, a sun and two
// ridges) handed to the app as the base64 image `scoped_space_banner_image` and
// `scoped_channel_cover_image` answer. A picture uploaded in the preview comes back as the JPEG
// the editor encoded; `sniffCoverSize` reads its pixel size for the summary.

const COVER_WIDTH = 1600;
const COVER_HEIGHT = 400;

export function coverSvg({ from, to, accent }) {
  return [
    `<svg xmlns="http://www.w3.org/2000/svg" width="${COVER_WIDTH}" height="${COVER_HEIGHT}" viewBox="0 0 1600 400">`,
    "<defs><linearGradient id=\"g\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"1\">",
    `<stop offset="0" stop-color="${from}"/><stop offset="1" stop-color="${to}"/>`,
    "</linearGradient></defs>",
    "<rect width=\"1600\" height=\"400\" fill=\"url(#g)\"/>",
    `<circle cx="1180" cy="150" r="90" fill="${accent}" opacity="0.85"/>`,
    "<path d=\"M0 400 L0 290 L240 170 L430 270 L690 120 L960 300 L1210 210 L1600 330 L1600 400 Z\" fill=\"#000\" opacity=\"0.28\"/>",
    "<path d=\"M0 400 L0 340 L300 260 L560 340 L860 240 L1150 350 L1600 280 L1600 400 Z\" fill=\"#000\" opacity=\"0.34\"/>",
    "</svg>",
  ].join("");
}

/** The cover image as `scoped_space_banner_image` and `scoped_channel_cover_image` answer it. */
export function coverImage(spec) {
  return {
    mediaType: "image/svg+xml",
    pixelWidth: COVER_WIDTH,
    pixelHeight: COVER_HEIGHT,
    dataBase64: btoa(coverSvg(spec)),
  };
}

/** The summary a fixture cover starts with, as the Space list and channel list carry it. */
export function coverSummary(spec, operationId) {
  return {
    operationId,
    mediaType: "image/svg+xml",
    pixelWidth: COVER_WIDTH,
    pixelHeight: COVER_HEIGHT,
    encodedBytes: coverSvg(spec).length,
    focalX: spec.focalX ?? 50,
    focalY: spec.focalY ?? 50,
    available: spec.available !== false,
  };
}

/** The pixel size of an uploaded JPEG (its first start-of-frame marker), or the stored size when it is none. */
export function sniffCoverSize(base64) {
  const binary = atob(base64);
  const byte = (index) => binary.charCodeAt(index);
  let offset = 2;
  while (offset + 9 < binary.length) {
    if (byte(offset) !== 0xff) break;
    const marker = byte(offset + 1);
    const length = (byte(offset + 2) << 8) | byte(offset + 3);
    if (marker >= 0xc0 && marker <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(marker)) {
      return { pixelHeight: (byte(offset + 5) << 8) | byte(offset + 6), pixelWidth: (byte(offset + 7) << 8) | byte(offset + 8) };
    }
    offset += 2 + length;
  }
  return { pixelWidth: COVER_WIDTH, pixelHeight: COVER_HEIGHT };
}
