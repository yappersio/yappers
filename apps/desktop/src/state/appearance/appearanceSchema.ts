// The device-scoped appearance document (design-system 2.3). Version 2 added
// `relayLabels` with a clean reset: a version 1 document is not read, the
// device starts from the defaults. A later field needs version 3 the same
// way. `public/boot-appearance.js` carries an inline copy of this parser;
// `bootParity.test.ts` keeps the two identical.

import { isLookId, type LookId } from "../../shared/theme/experiences";
import { DEFAULT_TERMINAL_COLORS, parseTerminalColors, type TerminalColors } from "./terminalColors";

export const APPEARANCE_VERSION = 2;
export const APPEARANCE_STORAGE_KEY = "hub.appearance.v2";
export const APPEARANCE_MAX_BYTES = 2_048;

export type LookSelection =
  | { kind: "fixed"; look: LookId }
  | { kind: "auto"; day: LookId; night: LookId };
export type SchemePreference = "light" | "dark" | "system";
export type AppearanceMaterial = "glass" | "tinted" | "solid";
export type AppearanceMotion = "system" | "full" | "reduced";
export type AppearancePortals = "full" | "quick" | "off";
export type AppearanceAmbient = "on" | "low" | "off";
export type AppearanceDensity = "comfortable" | "compact";
export type AppearanceRelayLabels = "on" | "off";

export interface AppearanceDocument {
  version: 2;
  selection: LookSelection;
  /** The last Light / Dark / Match Windows choice (design-system 10.12.3.1). */
  schemePreference: SchemePreference;
  material: AppearanceMaterial;
  motion: AppearanceMotion;
  portals: AppearancePortals;
  ambient: AppearanceAmbient;
  density: AppearanceDensity;
  terminalColors: TerminalColors;
  /** Relay's header row: names while they fit, or icons at every width. */
  relayLabels: AppearanceRelayLabels;
  /** True while the value was set by the graphics safety check, not by the user. */
  autoTuned: { material: boolean; ambient: boolean };
  /** Epoch ms of the last explicit pick; null until one is committed. */
  pickedAt: number | null;
}

/** The pair the experience picker works on (design-system 10.12.3.1). */
export interface PickerChoice {
  selection: LookSelection;
  schemePreference: SchemePreference;
}

export const DEFAULT_APPEARANCE: AppearanceDocument = {
  version: 2,
  selection: { kind: "auto", day: "sky-light", night: "sky-dark" },
  schemePreference: "system",
  material: "glass",
  motion: "system",
  portals: "full",
  ambient: "on",
  density: "comfortable",
  terminalColors: DEFAULT_TERMINAL_COLORS,
  relayLabels: "on",
  autoTuned: { material: false, ambient: false },
  pickedAt: null,
};

const DOCUMENT_KEYS = [
  "version",
  "selection",
  "schemePreference",
  "material",
  "motion",
  "portals",
  "ambient",
  "density",
  "terminalColors",
  "relayLabels",
  "autoTuned",
  "pickedAt",
] as const;

/**
 * Strict parse: unknown keys, unknown ids or wrong types make the whole
 * document invalid (`null`); the caller replaces it with the defaults.
 */
export function parseAppearance(input: unknown): AppearanceDocument | null {
  if (!isRecord(input) || !hasExactKeys(input, DOCUMENT_KEYS)) return null;
  const selection = parseSelection(input.selection);
  const autoTuned = input.autoTuned;
  const terminalColors = parseTerminalColors(input.terminalColors);
  if (
    input.version !== APPEARANCE_VERSION ||
    selection === null ||
    terminalColors === null ||
    !isOneOf(input.schemePreference, ["light", "dark", "system"]) ||
    !isOneOf(input.material, ["glass", "tinted", "solid"]) ||
    !isOneOf(input.motion, ["system", "full", "reduced"]) ||
    !isOneOf(input.portals, ["full", "quick", "off"]) ||
    !isOneOf(input.ambient, ["on", "low", "off"]) ||
    !isOneOf(input.density, ["comfortable", "compact"]) ||
    !isOneOf(input.relayLabels, ["on", "off"]) ||
    !isRecord(autoTuned) ||
    !hasExactKeys(autoTuned, ["material", "ambient"]) ||
    typeof autoTuned.material !== "boolean" ||
    typeof autoTuned.ambient !== "boolean" ||
    !(input.pickedAt === null || isFiniteNumber(input.pickedAt))
  ) {
    return null;
  }
  return {
    version: APPEARANCE_VERSION,
    selection,
    schemePreference: input.schemePreference,
    material: input.material,
    motion: input.motion,
    portals: input.portals,
    ambient: input.ambient,
    density: input.density,
    terminalColors,
    relayLabels: input.relayLabels,
    autoTuned: { material: autoTuned.material, ambient: autoTuned.ambient },
    pickedAt: input.pickedAt,
  };
}

function parseSelection(input: unknown): LookSelection | null {
  if (!isRecord(input)) return null;
  if (input.kind === "fixed" && hasExactKeys(input, ["kind", "look"]) && isLookId(input.look)) {
    return { kind: "fixed", look: input.look };
  }
  if (
    input.kind === "auto" &&
    hasExactKeys(input, ["kind", "day", "night"]) &&
    isLookId(input.day) &&
    isLookId(input.night)
  ) {
    return { kind: "auto", day: input.day, night: input.night };
  }
  return null;
}

export function selectionsEqual(a: LookSelection, b: LookSelection): boolean {
  if (a.kind === "fixed") return b.kind === "fixed" && a.look === b.look;
  return b.kind === "auto" && a.day === b.day && a.night === b.night;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function hasExactKeys(record: Record<string, unknown>, keys: readonly string[]): boolean {
  const own = Object.keys(record);
  return own.length === keys.length && keys.every((key) => own.includes(key));
}

function isFiniteNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

function isOneOf<Value extends string>(value: unknown, allowed: readonly Value[]): value is Value {
  return typeof value === "string" && (allowed as readonly string[]).includes(value);
}
