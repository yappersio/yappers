// What the app may fetch by itself among the photos of direct messages that wait for a device that
// has them. The reader's choice (Settings, Downloads) and a phone's transport are known here only, so
// what they come to is reported to the app when the shell starts and whenever one of them changes.
// Until then the app fetches no photo by itself.

import { setDmPhotoDownloads, type DmPhotoDownloads } from "../../bridge/dmAttachmentsBridge";
import { canAutomaticallyDownloadPhoto, photoAutoDownload, subscribeAutoDownloadPolicy } from "../../shared/files/autoDownloadPolicy";

/** The choice and the transport as the app needs them: `paused` where only the transport says no. */
export function dmPhotoDownloads(): DmPhotoDownloads {
  const choice = photoAutoDownload();
  if (choice === "never") return "off";
  // A friend's photo: whatever holds it back now is the transport.
  if (!canAutomaticallyDownloadPhoto(true)) return "paused";
  return choice === "everyone" ? "everyone" : "friends";
}

/** Reports now and at every change, until the returned stop is called. */
export function reportDmPhotoDownloads(report: (choice: DmPhotoDownloads) => Promise<void> = setDmPhotoDownloads): () => void {
  let told: DmPhotoDownloads | null = null;
  const tell = () => {
    const choice = dmPhotoDownloads();
    if (choice === told) return;
    told = choice;
    // One that did not arrive is told again at the next change.
    report(choice).catch(() => { if (told === choice) told = null; });
  };
  tell();
  return subscribeAutoDownloadPolicy(tell);
}
