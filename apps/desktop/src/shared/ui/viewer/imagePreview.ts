import { detectFileKind, fileExtension } from "../../files/fileKind";

/** Manual reduced-motion GIF output: at most 4096 on either axis / 16MP. */
export const MANUAL_STATIC_IMAGE_MAX_AXIS = 4096;

export function extendedImage(source: { fileName: string; mediaType: string }): boolean {
  return ["image/gif", "image/webp"].includes(source.mediaType.toLowerCase()) ||
    ["gif", "webp"].includes(fileExtension(source.fileName).toLowerCase());
}

export function gifImage(source: { fileName: string; mediaType: string }): boolean {
  if (detectFileKind(source.fileName, source.mediaType).kind !== "image") return false;
  const type = source.mediaType.split(";")[0]?.trim().toLowerCase() ?? "";
  if (type.startsWith("image/")) return type === "image/gif";
  return fileExtension(source.fileName).toLowerCase() === "gif";
}

export function releaseImageUrl(url: string | null): void {
  if (url?.startsWith("blob:")) URL.revokeObjectURL(url);
}

/** Decode only native-validated input. No animated IMG is created while making a static frame. */
export async function prepareImageUrl(
  bytes: ArrayBuffer,
  mimeType: string,
  options: { still: boolean; maxAxis: number; live(): boolean },
): Promise<string | null> {
  if (!options.live()) return null;
  const blob = new Blob([bytes], { type: mimeType });
  if (!options.still) return options.live() ? URL.createObjectURL(blob) : null;
  let bitmap: ImageBitmap | null = null;
  try {
    bitmap = await createImageBitmap(blob);
    if (!options.live() || !Number.isSafeInteger(bitmap.width) ||
      !Number.isSafeInteger(bitmap.height) || bitmap.width < 1 || bitmap.height < 1) return null;
    const scale = Math.min(1, options.maxAxis / bitmap.width, options.maxAxis / bitmap.height);
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.floor(bitmap.width * scale));
    canvas.height = Math.max(1, Math.floor(bitmap.height * scale));
    try {
      const context = canvas.getContext("2d");
      if (context === null) return null;
      context.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
      const encoded = await new Promise<Blob | null>((resolve) => {
        canvas.toBlob(resolve, "image/png");
      });
      if (!options.live() || encoded === null) return null;
      return URL.createObjectURL(encoded);
    } finally {
      canvas.width = 0;
      canvas.height = 0;
    }
  } catch { return null; }
  finally { bitmap?.close(); }
}
