// The send-time setup form's model (ADR 0069): a draft per declared field, the checks the host
// repeats (`webxdc/setup.rs`), and the values the send commands carry. Pure, so the dialog and the
// tests share it.

import type { YappSetupField, YappSetupValues } from "../../bridge/yappSetupBridge";

/** What the form holds: text for text and number fields, a flag, a choice id, or list rows. */
export type YappSetupDraft = Record<string, string | boolean | string[]>;

/** The messages a check names, from the `webxdc` catalog. */
export interface YappSetupCheckText {
  setupTooLong(max: number): string;
  setupItemsMin(min: number): string;
  setupDuplicate: string;
  setupNumber: string;
  setupNumberRange(min: number, max: number): string;
  setupNumberWhole: string;
  setupControl: string;
}

const CONTROL = /\p{Cc}/u;
const CONTROL_BUT_NEWLINE = /[^\P{Cc}\n]/u;

function chars(text: string): number {
  return [...text].length;
}

/** A field's or option's label in `locale`, then its base language, then as declared. */
export function setupLabel(entry: { label: string; l10n: Record<string, string> }, locale: string): string {
  return entry.l10n[locale] ?? entry.l10n[locale.split("-")[0] ?? ""] ?? entry.label;
}

/** The draft a form opens with: the declared defaults, and as many list rows as the minimum asks. */
export function initialSetupDraft(fields: readonly YappSetupField[]): YappSetupDraft {
  const draft: YappSetupDraft = {};
  for (const field of fields) {
    switch (field.type) {
      case "text":
      case "multiline":
        draft[field.id] = "";
        break;
      case "number":
        draft[field.id] = field.default === null ? "" : String(field.default);
        break;
      case "bool":
        draft[field.id] = field.default;
        break;
      case "choice":
        draft[field.id] = field.default ?? (field.required ? field.options[0]?.id ?? "" : "");
        break;
      case "list":
        draft[field.id] = Array.from({ length: Math.min(field.maxItems, Math.max(field.minItems, 1)) }, () => "");
        break;
    }
  }
  return draft;
}

function textOf(value: string | boolean | string[] | undefined): string {
  return typeof value === "string" ? value : "";
}

function textProblem(text: string, maxLength: number, multiline: boolean, copy: YappSetupCheckText): string | null {
  if ((multiline ? CONTROL_BUT_NEWLINE : CONTROL).test(multiline ? text.replace(/\r\n/gu, "\n") : text)) return copy.setupControl;
  if (chars(text.trim()) > maxLength) return copy.setupTooLong(maxLength);
  return null;
}

/**
 * Each field's problem, or null. An empty required field is not a problem to show (the send stays
 * off until it is filled); a value that the host would refuse is.
 */
export function setupProblems(
  fields: readonly YappSetupField[],
  draft: YappSetupDraft,
  copy: YappSetupCheckText,
): Record<string, string | null> {
  const problems: Record<string, string | null> = {};
  for (const field of fields) {
    const value = draft[field.id];
    let problem: string | null = null;
    switch (field.type) {
      case "text":
      case "multiline":
        problem = textProblem(textOf(value), field.maxLength, field.type === "multiline", copy);
        break;
      case "number": {
        const text = textOf(value).trim();
        if (text === "") break;
        const number = Number(text.replace(",", "."));
        if (!Number.isFinite(number)) problem = copy.setupNumber;
        else if (field.integer && !Number.isInteger(number)) problem = copy.setupNumberWhole;
        else if (number < field.min || number > field.max) problem = copy.setupNumberRange(field.min, field.max);
        break;
      }
      case "list": {
        const rows = Array.isArray(value) ? value : [];
        problem = rows.map((row) => textProblem(row, field.maxLength, false, copy)).find((found) => found !== null) ?? null;
        const kept = rows.map((row) => row.trim()).filter((row) => row !== "");
        if (problem === null && new Set(kept).size !== kept.length) problem = copy.setupDuplicate;
        if (problem === null && kept.length > 0 && kept.length < field.minItems) problem = copy.setupItemsMin(field.minItems);
        break;
      }
      case "bool":
      case "choice":
        break;
    }
    problems[field.id] = problem;
  }
  return problems;
}

/** The values the host checks again, or null while a required field is empty or a value is refused. */
export function setupValues(
  fields: readonly YappSetupField[],
  draft: YappSetupDraft,
  copy: YappSetupCheckText,
): YappSetupValues | null {
  const problems = setupProblems(fields, draft, copy);
  if (Object.values(problems).some((problem) => problem !== null)) return null;
  const values: YappSetupValues = {};
  for (const field of fields) {
    const value = draft[field.id];
    let out: string | number | boolean | string[] | null = null;
    switch (field.type) {
      case "text":
      case "multiline": {
        const text = textOf(value).trim();
        out = text === "" ? null : text;
        break;
      }
      case "number": {
        const text = textOf(value).trim();
        out = text === "" ? null : Number(text.replace(",", "."));
        break;
      }
      case "bool":
        out = value === true;
        break;
      case "choice":
        out = textOf(value) === "" ? null : textOf(value);
        break;
      case "list": {
        const kept = (Array.isArray(value) ? value : []).map((row) => row.trim()).filter((row) => row !== "");
        out = kept.length === 0 ? null : kept;
        if (out !== null && field.required && kept.length < Math.max(1, field.minItems)) return null;
        break;
      }
    }
    if (out === null) {
      if (field.required) return null;
      continue;
    }
    values[field.id] = out;
  }
  return values;
}
