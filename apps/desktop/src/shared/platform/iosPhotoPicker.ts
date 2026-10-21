import { requestAndroidNative } from "./androidNative";

/** Native Photos handles HEIC/iCloud; only a bounded, orientation-correct JPEG enters the cropper. */
export async function pickIosPhoto(): Promise<FileList | null> {
  const result = await requestAndroidNative<{ jpeg: string | null }>("photos.pick");
  if (result.jpeg === null) return null;
  if (typeof result.jpeg !== "string" || result.jpeg.length > 5_592_408) throw new Error("mobile_photo_failed");
  const decoded = atob(result.jpeg);
  const bytes = Uint8Array.from(decoded, (byte) => byte.charCodeAt(0));
  const transfer = new DataTransfer();
  transfer.items.add(new File([bytes], "photo.jpg", { type: "image/jpeg" }));
  return transfer.files;
}
