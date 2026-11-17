import type { Plugin } from "vite";

export interface EmojiGraphic {
  body: string;
  width: number;
  height: number;
}

export declare const EMOJI_GRAPHICS_URL_PREFIX: "/emoji/";
export declare const EMOJI_GRAPHICS_MODULE: "virtual:emoji-graphics";

export declare function normalizedHexcode(hexcode: string): string;
export declare function buildEmojiGraphics(): ReadonlyMap<string, EmojiGraphic>;
export declare function renderEmojiSvg(graphic: EmojiGraphic): string;
export declare function emojiGraphicsPlugin(): Plugin;
