import type { Plugin } from "vite";

export const BOOT_LOOK_IDS_TOKEN: string;
export const BOOT_APPEARANCE_TEMPLATE: string;
export function renderBootAppearance(source: string, lookIds: readonly string[]): string;
export function bootAppearancePlugin(lookIds: readonly string[]): Plugin;
