// The last text channel this device showed in a Space (#214). The voice stage's chat under the
// call falls back to it, so opening a voice channel never quietly moves the reader to the Space's
// first text channel. Device-local, bounded, and tolerant of unreadable storage.

const LAST_TEXT_KEY = "hub.spaces.lastText.v1";
const MAX_SPACES = 64;
const MAX_ID = 256;

type Stored = Pick<Storage, "getItem" | "setItem">;

function safeStorage(): Pick<Storage, "getItem" | "setItem"> | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
}

function readAll(storage: Pick<Storage, "getItem"> | null): Record<string, string> {
  try {
    const raw = storage?.getItem(LAST_TEXT_KEY);
    if (raw === undefined || raw === null) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return {};
    const out: Record<string, string> = {};
    for (const [spaceId, channelId] of Object.entries(parsed)) {
      if (typeof channelId !== "string" || channelId.length === 0 || channelId.length > MAX_ID) continue;
      if (spaceId.length === 0 || spaceId.length > MAX_ID) continue;
      out[spaceId] = channelId;
    }
    return out;
  } catch {
    return {};
  }
}

/** The last text channel shown in `spaceId` on this device, if any. */
export function readLastTextChannel(
  spaceId: string,
  storage: Pick<Storage, "getItem"> | null = safeStorage(),
): string | null {
  return readAll(storage)[spaceId] ?? null;
}

/** Records `channelId` as the last text channel shown in `spaceId` on this device. */
export function writeLastTextChannel(
  spaceId: string,
  channelId: string,
  storage: Stored | null = safeStorage(),
): void {
  if (storage === null || spaceId.length === 0 || channelId.length === 0) return;
  const all = readAll(storage);
  delete all[spaceId];
  all[spaceId] = channelId;
  const bounded = Object.fromEntries(Object.entries(all).slice(-MAX_SPACES));
  try {
    storage.setItem(LAST_TEXT_KEY, JSON.stringify(bounded));
  } catch {
    // A private window or blocked storage: the stage falls back to the first text channel.
  }
}
