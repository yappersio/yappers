// The template icon is a PNG or WebP data URL. The Space avatar pipeline
// accepts PNG/JPEG, so a WebP is drawn once and encoded as PNG before it is
// saved; a PNG is decoded once too, so a broken image is refused before a
// Space is made. The preview uses a blob URL because the CSP allows blob:,
// not data:.

import type { ScopedSpaceAvatarImage } from "../../bridge/scopedAvatarBridge";
import { encodeScopedSpaceAvatar } from "../scopedSpaces/scopedAvatarActions";
import type { SpaceTemplateIcon } from "./format";

function base64Bytes(base64: string): Uint8Array {
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index);
  return bytes;
}

/** A fresh copy the Blob constructor accepts, independent of the view's buffer type. */
function blobBytes(bytes: Uint8Array): ArrayBuffer {
  return bytes.slice().buffer as ArrayBuffer;
}

export function iconDataUrl(icon: SpaceTemplateIcon): string {
  return `data:${icon.mediaType};base64,${icon.base64}`;
}

export function iconBlob(icon: SpaceTemplateIcon): Blob {
  return new Blob([blobBytes(base64Bytes(icon.base64))], { type: icon.mediaType });
}

function loadImage(url: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const image = new Image();
    image.onload = () => resolve(image);
    image.onerror = () => reject(new Error("template icon could not be decoded"));
    image.src = url;
  });
}

/** The Space avatar's bounds: each side and the pixel count. */
const AVATAR_MAX_SIDE = 1024;
const AVATAR_MAX_PIXELS = 1_048_576;

async function pngBase64(dataBase64: string, mediaType: string): Promise<string | null> {
  let url: string | null = null;
  try {
    const blob = new Blob([blobBytes(base64Bytes(dataBase64))], { type: mediaType });
    url = URL.createObjectURL(blob);
    const image = await loadImage(url);
    const { naturalWidth: width, naturalHeight: height } = image;
    if (width < 1 || height < 1 || width > AVATAR_MAX_SIDE || height > AVATAR_MAX_SIDE
      || width * height > AVATAR_MAX_PIXELS) return null;
    if (mediaType === "image/png") return dataBase64;
    const canvas = document.createElement("canvas");
    canvas.width = image.naturalWidth;
    canvas.height = image.naturalHeight;
    const context = canvas.getContext("2d");
    if (context === null || canvas.width === 0 || canvas.height === 0) return null;
    context.drawImage(image, 0, 0);
    const encoded = canvas.toDataURL("image/png");
    return encoded.slice(encoded.indexOf(",") + 1);
  } catch {
    return null;
  } finally {
    if (url !== null) URL.revokeObjectURL(url);
  }
}

/**
 * The base64 the Space avatar command takes, or `null` when the icon cannot be encoded. It goes
 * through the avatar encoding (`encodeScopedSpaceAvatar`) like a cropped icon, so a chunk the
 * backend refuses -- an ICC profile a WebKit canvas wrote -- is dropped first.
 */
export async function iconAvatarBase64(icon: SpaceTemplateIcon): Promise<string | null> {
  const encoded = await pngBase64(icon.base64, icon.mediaType);
  if (encoded === null || encoded.length === 0) return null;
  const avatar = encodeScopedSpaceAvatar(base64Bytes(encoded), "image/png");
  return avatar.kind === "valid" ? avatar.avatarBase64 : null;
}

/** A Space avatar as a template icon: PNG kept as it is, anything else re-encoded as PNG. */
export async function iconFromAvatar(image: ScopedSpaceAvatarImage | null): Promise<SpaceTemplateIcon | null> {
  if (image === null) return null;
  const encoded = await pngBase64(image.dataBase64, image.mediaType);
  return encoded === null ? null : { mediaType: "image/png", base64: encoded };
}
