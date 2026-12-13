/** Types for `screen-share-backend.mjs`, the preview's screen sharing (T13, SS5 and SS6). */

/** The event the mock announces every change of the screen share state with. */
export const SCREEN_SHARE_CHANGED_EVENT: string;

/** The fields of one frame message the mock builds (`src/bridge/screenShareFrame.ts`). */
export interface MockFrameHeader {
  keyframe: boolean;
  /** The share's number, as decimal text. */
  generation: string;
  sequence: number;
  timestampUs: number;
}

/** One VP8 frame message: 28 bytes of header, then `payload`. */
export function frameMessage(header: MockFrameHeader, payload: Uint8Array): ArrayBuffer;

export interface MockPreset {
  resolution: "p720" | "p1080" | "p1440" | "source";
  frameRate: 15 | 30 | 60;
  maxWidth: number;
  maxHeight: number;
  targetBps: number;
  directViewers: number;
}

/** The size presets at every frame rate: what each costs and how many viewers it feeds directly. */
export function screenSharePresets(options: { privacyMode: boolean }): MockPreset[];

/** What a scripted streamer's console controls do (`__HUB_PREVIEW__.backend.screenShare`). */
export interface ScreenShareControls {
  watchCount(): number;
  /** A scripted streamer stops sharing. */
  endStream(personKey: string): void;
  /** A scripted streamer goes live again. */
  startStream(personKey: string): void;
  /** The share tells its sharer the quality was lowered. */
  sharerNotice(kind: import("../../src/bridge/screenShareBridge").ShareNotice): void;
  /** The watch tells its viewer the picture stalls. */
  viewerNotice(kind: "reconnecting" | "catching_up"): void;
  /** The watch ends for `reason`. */
  endWatch(reason: string): void;
}
