import { isMobileRuntime } from "../platform/mobileRuntime";
import { accountStorage } from "../storage/scopedStorage";

/**
 * Which received photos download on their own (Settings, Downloads). Videos, documents and every
 * other file never do: they wait for a tap. Native still caps an automatic download at 8 MiB.
 * - `everyone`: from anyone who can send to this device;
 * - `trusted`: from friends and in Spaces the reader is in, not from a DM with a stranger;
 * - `wifi`: `trusted`, and on a phone only over Wi-Fi;
 * - `never`: every photo waits for a tap.
 */
export type PhotoAutoDownload = "everyone" | "trusted" | "wifi" | "never";
export const PHOTO_AUTO_DOWNLOAD_CHOICES: readonly PhotoAutoDownload[] = ["everyone", "trusted", "wifi", "never"];
export const DEFAULT_PHOTO_AUTO_DOWNLOAD: PhotoAutoDownload = "trusted";

export type MobileNetworkKind = "wifi" | "cellular" | "other" | "offline" | "unknown";

const KEY = "yappers.auto-download.photos.v1";
const EVENT = "hub:auto-download-policy";

/** Whether a photo may download on its own: the reader's choice, the sender and the transport. */
export function automaticPhotoAllowed(policy: PhotoAutoDownload, facts: {
  mobile: boolean; network: MobileNetworkKind; trustedSender: boolean;
}): boolean {
  if (policy === "never") return false;
  // A disconnected phone starts nothing; an unidentified transport (iOS reports none) is live.
  if (facts.mobile && facts.network === "offline") return false;
  if (policy === "everyone") return true;
  if (!facts.trustedSender) return false;
  // A desktop cannot tell its transport: Wi-Fi only means friends and Spaces there.
  return policy === "trusted" || !facts.mobile || facts.network === "wifi";
}

/** Only the Android bridge currently reports the active transport. */
export function canDetectWifi(): boolean {
  const native = (globalThis.window as Window & { HubMobile?: { network?(): string } })?.HubMobile;
  return typeof native?.network === "function";
}

export function photoAutoDownload(): PhotoAutoDownload {
  try {
    const stored = accountStorage.getItem(KEY);
    if (stored === "wifi" && !canDetectWifi()) return DEFAULT_PHOTO_AUTO_DOWNLOAD;
    return PHOTO_AUTO_DOWNLOAD_CHOICES.find((choice) => choice === stored) ?? DEFAULT_PHOTO_AUTO_DOWNLOAD;
  } catch { return DEFAULT_PHOTO_AUTO_DOWNLOAD; }
}

export function setPhotoAutoDownload(choice: PhotoAutoDownload): void {
  try { accountStorage.setItem(KEY, choice); } catch { /* The control shows the choice actually stored. */ }
  window.dispatchEvent(new Event(EVENT));
}

export function mobileNetworkKind(): MobileNetworkKind {
  try {
    const native = (window as Window & { HubMobile?: { network(): string } }).HubMobile;
    const value: unknown = JSON.parse(native?.network() ?? "{}");
    const kind = (value as { kind?: unknown })?.kind;
    return kind === "wifi" || kind === "cellular" || kind === "other" || kind === "offline" ? kind : "unknown";
  } catch { return "unknown"; }
}

export function canAutomaticallyDownloadPhoto(trustedSender: boolean): boolean {
  const mobile = isMobileRuntime();
  return automaticPhotoAllowed(photoAutoDownload(), { mobile, network: mobile ? mobileNetworkKind() : "unknown", trustedSender });
}

export function subscribeAutoDownloadPolicy(listener: () => void): () => void {
  window.addEventListener("hub:mobile-network", listener);
  window.addEventListener(EVENT, listener);
  window.addEventListener("storage", listener);
  return () => {
    window.removeEventListener("hub:mobile-network", listener);
    window.removeEventListener(EVENT, listener);
    window.removeEventListener("storage", listener);
  };
}
