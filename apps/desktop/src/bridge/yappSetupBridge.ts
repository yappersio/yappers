// Yapp setup fields (ADR 0069): the typed values a Yapp asks its sender for before it goes out.
// The host reads them from the bundle's `[[yappers.setup]]` (`webxdc/setup.rs`); this parser
// rechecks every bound it promises, so a form is never built from a shape the host did not send.

import { invoke } from "@tauri-apps/api/core";

import { BridgeValidationError } from "./commandErrors";
import { array, assertBoolean, exactKeys, record } from "./scopedValidation";

export interface YappSetupOption {
  id: string;
  label: string;
  l10n: Record<string, string>;
}

interface SetupBase {
  id: string;
  label: string;
  l10n: Record<string, string>;
  required: boolean;
}

export type YappSetupField =
  | (SetupBase & { type: "text" | "multiline"; maxLength: number })
  | (SetupBase & { type: "number"; min: number; max: number; integer: boolean; default: number | null })
  | (SetupBase & { type: "bool"; default: boolean })
  | (SetupBase & { type: "choice"; options: YappSetupOption[]; default: string | null })
  | (SetupBase & { type: "list"; minItems: number; maxItems: number; maxLength: number });

/** A value the form hands to the send commands, by field id. */
export type YappSetupValues = Record<string, string | number | boolean | string[]>;

/** `MAX_SETUP_FIELDS`, `MAX_SETUP_OPTIONS`, `MAX_SETUP_LIST_ITEMS` and the text caps in `setup.rs`. */
const MAX_FIELDS = 16;
const MAX_OPTIONS = 16;
const MAX_ITEMS = 32;
const MAX_TEXT = 1_000;
const MAX_MULTILINE = 4_000;
const MAX_ITEM = 500;
const MAX_NUMBER = 1e15;
const ID = /^[a-z][a-z0-9_]{0,31}$/u;
const LANGUAGE = /^[A-Za-z][A-Za-z0-9-]{1,34}$/u;
const BASE_KEYS = ["id", "label", "l10n", "required", "type"] as const;

function plainLabel(value: unknown, field: string): string {
  if (typeof value !== "string" || value.trim() === "" || [...value].length > 80 || /\p{Cc}/u.test(value)) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  return value;
}

function labels(value: unknown, field: string): Record<string, string> {
  const map = record(value, field);
  const out: Record<string, string> = Object.create(null);
  const entries = Object.entries(map);
  if (entries.length > 16) throw new BridgeValidationError(`${field} has too many languages`);
  for (const [language, text] of entries) {
    if (!LANGUAGE.test(language)) throw new BridgeValidationError(`${field} language is invalid`);
    out[language] = plainLabel(text, field);
  }
  return out;
}

function count(value: unknown, min: number, max: number, field: string): number {
  if (typeof value !== "number" || !Number.isInteger(value) || value < min || value > max) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  return value;
}

function bound(value: unknown, field: string): number {
  if (typeof value !== "number" || !Number.isFinite(value) || Math.abs(value) > MAX_NUMBER) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  return value;
}

function id(value: unknown, field: string): string {
  if (typeof value !== "string" || !ID.test(value)) throw new BridgeValidationError(`${field} is invalid`);
  return value;
}

export function parseYappSetupField(value: unknown): YappSetupField {
  const dto = record(value, "Yapp setup field");
  assertBoolean(dto.required, "Yapp setup field required");
  const base: SetupBase = {
    id: id(dto.id, "Yapp setup field id"),
    label: plainLabel(dto.label, "Yapp setup field label"),
    l10n: labels(dto.l10n, "Yapp setup field labels"),
    required: dto.required,
  };
  switch (dto.type) {
    case "text":
    case "multiline":
      exactKeys(dto, [...BASE_KEYS, "maxLength"], "Yapp setup field");
      return { ...base, type: dto.type, maxLength: count(dto.maxLength, 1, dto.type === "text" ? MAX_TEXT : MAX_MULTILINE, "Yapp setup length") };
    case "number": {
      exactKeys(dto, [...BASE_KEYS, "min", "max", "integer", "default"], "Yapp setup field");
      const min = bound(dto.min, "Yapp setup minimum");
      const max = bound(dto.max, "Yapp setup maximum");
      assertBoolean(dto.integer, "Yapp setup integer");
      const fallback = dto.default === null ? null : bound(dto.default, "Yapp setup default");
      if (min > max || (fallback !== null && (fallback < min || fallback > max))) {
        throw new BridgeValidationError("Yapp setup number bounds are invalid");
      }
      return { ...base, type: "number", min, max, integer: dto.integer as boolean, default: fallback };
    }
    case "bool":
      exactKeys(dto, [...BASE_KEYS, "default"], "Yapp setup field");
      assertBoolean(dto.default, "Yapp setup default");
      return { ...base, type: "bool", default: dto.default as boolean };
    case "choice": {
      exactKeys(dto, [...BASE_KEYS, "options", "default"], "Yapp setup field");
      const options = array(dto.options, "Yapp setup options").map((entry): YappSetupOption => {
        const option = record(entry, "Yapp setup option");
        exactKeys(option, ["id", "label", "l10n"], "Yapp setup option");
        return {
          id: id(option.id, "Yapp setup option id"),
          label: plainLabel(option.label, "Yapp setup option label"),
          l10n: labels(option.l10n, "Yapp setup option labels"),
        };
      });
      if (options.length < 2 || options.length > MAX_OPTIONS || new Set(options.map((option) => option.id)).size !== options.length) {
        throw new BridgeValidationError("Yapp setup options are invalid");
      }
      const fallback = dto.default === null ? null : id(dto.default, "Yapp setup default");
      if (fallback !== null && !options.some((option) => option.id === fallback)) {
        throw new BridgeValidationError("Yapp setup default is invalid");
      }
      return { ...base, type: "choice", options, default: fallback };
    }
    case "list": {
      exactKeys(dto, [...BASE_KEYS, "minItems", "maxItems", "maxLength"], "Yapp setup field");
      const maxItems = count(dto.maxItems, 1, MAX_ITEMS, "Yapp setup item count");
      return {
        ...base,
        type: "list",
        minItems: count(dto.minItems, 0, maxItems, "Yapp setup item count"),
        maxItems,
        maxLength: count(dto.maxLength, 1, MAX_ITEM, "Yapp setup item length"),
      };
    }
    default:
      throw new BridgeValidationError("Yapp setup field type is invalid");
  }
}

export function parseYappSetupFields(value: unknown): YappSetupField[] {
  const fields = array(value, "Yapp setup fields").map(parseYappSetupField);
  if (fields.length > MAX_FIELDS || new Set(fields.map((field) => field.id)).size !== fields.length) {
    throw new BridgeValidationError("Yapp setup fields are invalid");
  }
  return fields;
}

/** The setup fields a picked bundle declares; empty for a Yapp that needs none. */
export async function webxdcBundleSetup(bundle: Uint8Array): Promise<YappSetupField[]> {
  return parseYappSetupFields(await invoke<unknown>("webxdc_bundle_setup", { bundle: Array.from(bundle) }));
}
