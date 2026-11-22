// Screen sharing for the preview (T13, SS5 and SS6): who is live in which voice channel, and the
// options of a device, in each world that has any. Only the `screen-share-*` worlds carry a script,
// so every other screenshot is as it was. The mock itself is `screen-share-backend.mjs`.

/**
 * The Lounge of Tokyo Crew: Aiko shares her screen. `viewers` are the people who join this device's
 * own share after it goes live, one after the other; `dmPeer` is the friend a DM call's share
 * belongs to (the world starts in a call with them, `dm-calls.mjs`).
 */
const LOUNGE_STREAM = [{ person: "aiko", space: "tokyo", channel: "lounge" }];

const SCREEN_SHARE_WORLDS = {
  // Not in the call: the channel list shows Aiko's LIVE badge.
  "screen-share-away": { streamers: LOUNGE_STREAM, viewers: [] },
  // In the Lounge with Aiko live: tiles with Watch, and a share of this device to try.
  "screen-share-voice": { streamers: LOUNGE_STREAM, viewers: ["aiko", "kenji"] },
  // Privacy mode: the modal offers 720p and 1080p at 30 fps at most.
  "screen-share-privacy": { streamers: [], viewers: ["aiko"], privacyMode: true },
  // A device that cannot capture: no Share screen anywhere.
  "screen-share-unsupported": { streamers: LOUNGE_STREAM, viewers: [], capture: "none" },
  // A Mac: Rust captures natively behind the system's picker (SS8).
  "screen-share-native": { streamers: LOUNGE_STREAM, viewers: ["aiko", "kenji"], capture: "native" },
  // A Windows PC whose native capture lists the screens and windows in the app's own picker.
  "screen-share-native-picker": {
    streamers: LOUNGE_STREAM,
    viewers: ["aiko", "kenji"],
    capture: "native",
    ownPicker: true,
  },
  // A Mac whose Screen Recording permission is off: the capture is refused.
  "screen-share-native-denied": {
    streamers: [],
    viewers: [],
    capture: "native",
    nativeDenied: true,
  },
  // A DM call with Aiko, who shares her screen in it.
  "screen-share-dm": { streamers: [], viewers: [], dmPeer: "aiko", dmSharing: true },
};

/** The screen sharing part of the world `scenario`, or `null` for a world with none. */
export function screenShareWorldFor(scenario) {
  if (!Object.hasOwn(SCREEN_SHARE_WORLDS, scenario)) return null;
  return structuredClone(SCREEN_SHARE_WORLDS[scenario]);
}

/** Every scenario that carries screen sharing, for the world list. */
export const SCREEN_SHARE_WORLD_NAMES = Object.keys(SCREEN_SHARE_WORLDS);
