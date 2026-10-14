import { BridgeValidationError } from "./commandErrors";
// Opening a link in the default browser: the road every link of the app takes (test round 1, T23,
// the shared-content panel's Links tab). Only `http` and `https` ever open, in step with the
// `opener:allow-open-url` capability (`capabilities/main.json`); the plugin's own opening of
// `target="_blank"` links stays off (`lib.rs`), so a link opens only when the frontend calls for it,
// after the reader confirmed it.

import { openUrl } from "@tauri-apps/plugin-opener";

/** Whether `url` is an address the app may hand to the browser. */
export function isOpenableUrl(url: string): boolean {
  return /^https?:\/\/[^\s]+$/iu.test(url);
}

/** Opens `url` in the default browser; rejects for anything but an `http` or `https` address. */
export async function openExternalUrl(url: string): Promise<void> {
  if (!isOpenableUrl(url)) throw new BridgeValidationError("url is invalid");
  await openUrl(url);
}
