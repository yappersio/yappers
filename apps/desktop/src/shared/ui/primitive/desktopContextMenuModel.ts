export type DesktopTextAction =
  | "undo"
  | "cut"
  | "copy"
  | "paste"
  | "select-all";

export interface DesktopContextTargetFacts {
  kind: "input" | "textarea" | "contenteditable" | "select" | "other";
  inputType?: string;
  enabled: boolean;
  readOnly: boolean;
  secret: boolean;
  hasSelection: boolean;
  hasText: boolean;
}

export interface DesktopTextCapabilities {
  readClipboard: boolean;
  writeClipboard: boolean;
  undo: boolean;
}

export type DesktopTextActionAvailability = Record<DesktopTextAction, boolean>;

const selectionInputTypes = new Set([
  "text",
  "search",
  "tel",
  "url",
  "password",
]);

export function isDesktopTextEditorFacts(
  facts: DesktopContextTargetFacts,
): boolean {
  if (!facts.enabled) return false;
  if (facts.kind === "textarea" || facts.kind === "contenteditable") return true;
  return (
    facts.kind === "input" &&
    selectionInputTypes.has((facts.inputType ?? "text").toLowerCase())
  );
}

export function desktopTextActionAvailability(
  facts: DesktopContextTargetFacts,
  capabilities: DesktopTextCapabilities,
): DesktopTextActionAvailability {
  if (!isDesktopTextEditorFacts(facts)) {
    return {
      undo: false,
      cut: false,
      copy: false,
      paste: false,
      "select-all": false,
    };
  }
  return {
    undo: !facts.readOnly && capabilities.undo,
    cut:
      !facts.readOnly &&
      !facts.secret &&
      facts.hasSelection &&
      capabilities.writeClipboard,
    copy:
      !facts.secret && facts.hasSelection && capabilities.writeClipboard,
    paste: !facts.readOnly && capabilities.readClipboard,
    "select-all": facts.hasText,
  };
}

export function targetDefersToDesktopContextMenu(
  target: EventTarget | null,
): boolean {
  if (!(target instanceof Element)) return false;
  if (target.closest("input, textarea, select") !== null) return true;
  const element = target instanceof HTMLElement ? target : target.parentElement;
  return element?.isContentEditable === true;
}

type DesktopTextElement =
  | HTMLInputElement
  | HTMLTextAreaElement
  | HTMLElement;

export type DesktopTextEditorSnapshot =
  | {
      kind: "text-control";
      element: HTMLInputElement | HTMLTextAreaElement;
      value: string;
      start: number;
      end: number;
      selectedText: string;
      facts: DesktopContextTargetFacts;
    }
  | {
      kind: "contenteditable";
      element: HTMLElement;
      text: string;
      range: Range;
      selectedText: string;
      facts: DesktopContextTargetFacts;
    };

export function captureDesktopTextEditor(
  root: Document | HTMLElement,
  target: EventTarget | null,
): DesktopTextEditorSnapshot | null {
  if (!(target instanceof Element) || !root.contains(target)) return null;
  const element =
    target.closest<DesktopTextElement>("input, textarea") ??
    effectiveEditingHost(target);
  if (element === null) return null;

  if (element instanceof HTMLInputElement) {
    const start = element.selectionStart;
    const end = element.selectionEnd;
    const facts = factsForInput(element, start, end);
    if (!isDesktopTextEditorFacts(facts) || start === null || end === null) {
      return null;
    }
    return {
      kind: "text-control",
      element,
      value: element.value,
      start,
      end,
      selectedText: element.value.slice(start, end),
      facts,
    };
  }

  if (element instanceof HTMLTextAreaElement) {
    const start = element.selectionStart;
    const end = element.selectionEnd;
    const facts = factsForTextarea(element);
    if (!isDesktopTextEditorFacts(facts)) return null;
    return {
      kind: "text-control",
      element,
      value: element.value,
      start,
      end,
      selectedText: element.value.slice(start, end),
      facts,
    };
  }

  const enabled =
    element.isContentEditable && element.getAttribute("aria-disabled") !== "true";
  const range = rangeWithin(element);
  const text = element.textContent ?? "";
  const selectedText = range?.toString() ?? "";
  const facts: DesktopContextTargetFacts = {
    kind: "contenteditable",
    enabled,
    readOnly: false,
    secret: false,
    hasSelection: selectedText.length > 0,
    hasText: text.length > 0,
  };
  if (!isDesktopTextEditorFacts(facts)) return null;
  const capturedRange = range ?? caretAtEnd(element);
  return {
    kind: "contenteditable",
    element,
    text,
    range: capturedRange,
    selectedText,
    facts,
  };
}

export function snapshotIsCurrent(
  root: Document | HTMLElement,
  snapshot: DesktopTextEditorSnapshot,
): boolean {
  if (!snapshot.element.isConnected || !root.contains(snapshot.element)) return false;
  if (snapshot.kind === "text-control") {
    const facts =
      snapshot.element instanceof HTMLInputElement
        ? factsForInput(
            snapshot.element,
            snapshot.element.selectionStart,
            snapshot.element.selectionEnd,
          )
        : factsForTextarea(snapshot.element);
    return (
      sameEditorBoundary(snapshot.facts, facts) &&
      isDesktopTextEditorFacts(facts) &&
      snapshot.element.value === snapshot.value &&
      snapshot.element.selectionStart === snapshot.start &&
      snapshot.element.selectionEnd === snapshot.end
    );
  }
  return (
    effectiveEditingHost(snapshot.element) === snapshot.element &&
    snapshot.element.getAttribute("aria-disabled") !== "true" &&
    snapshot.element.textContent === snapshot.text &&
    snapshot.element.contains(snapshot.range.startContainer) &&
    snapshot.element.contains(snapshot.range.endContainer)
  );
}

/**
 * The text a Paste puts in: the host's clipboard first (no permission needed), then the webview's.
 * Rejects when neither holds text, so the caller can say the paste did not happen.
 */
export async function readPasteText(
  host: () => Promise<string | null>,
  web: (() => Promise<string>) | undefined,
): Promise<string> {
  const hosted = await host();
  if (hosted !== null) return hosted;
  if (web === undefined) throw new Error("clipboard_unavailable");
  return web();
}

export async function applyAsyncTextIfCurrent(
  readText: () => Promise<string>,
  isCurrent: () => boolean,
  applyText: (text: string) => void,
): Promise<boolean> {
  const text = await readText();
  if (!isCurrent()) return false;
  applyText(text);
  return true;
}

export function replaceSnapshotSelection(
  snapshot: DesktopTextEditorSnapshot,
  replacement: string,
  inputType: "deleteByCut" | "insertFromPaste",
): void {
  snapshot.element.focus({ preventScroll: true });
  if (snapshot.kind === "text-control") {
    const next =
      snapshot.value.slice(0, snapshot.start) +
      replacement +
      snapshot.value.slice(snapshot.end);
    setNativeTextControlValue(snapshot.element, next);
    const caret = snapshot.start + replacement.length;
    snapshot.element.setSelectionRange(caret, caret);
  } else {
    const selection = window.getSelection();
    selection?.removeAllRanges();
    selection?.addRange(snapshot.range);
    snapshot.range.deleteContents();
    if (replacement.length > 0) {
      const text = document.createTextNode(replacement);
      snapshot.range.insertNode(text);
      snapshot.range.setStartAfter(text);
      snapshot.range.collapse(true);
      selection?.removeAllRanges();
      selection?.addRange(snapshot.range);
    }
  }
  snapshot.element.dispatchEvent(
    new InputEvent("input", { bubbles: true, inputType, data: replacement }),
  );
}

export function selectSnapshotText(snapshot: DesktopTextEditorSnapshot): void {
  snapshot.element.focus({ preventScroll: true });
  if (snapshot.kind === "text-control") {
    snapshot.element.select();
    return;
  }
  const selection = window.getSelection();
  const range = document.createRange();
  range.selectNodeContents(snapshot.element);
  selection?.removeAllRanges();
  selection?.addRange(range);
}

function factsForInput(
  element: HTMLInputElement,
  start: number | null,
  end: number | null,
): DesktopContextTargetFacts {
  return {
    kind: "input",
    inputType: element.type,
    enabled: !element.disabled,
    readOnly: element.readOnly,
    secret:
      element.type === "password" ||
      autocompleteIsOneTimeCode(element.autocomplete),
    hasSelection: start !== null && end !== null && end > start,
    hasText: element.value.length > 0,
  };
}

function factsForTextarea(
  element: HTMLTextAreaElement,
): DesktopContextTargetFacts {
  return {
    kind: "textarea",
    enabled: !element.disabled,
    readOnly: element.readOnly,
    secret: autocompleteIsOneTimeCode(element.autocomplete),
    hasSelection: element.selectionEnd > element.selectionStart,
    hasText: element.value.length > 0,
  };
}

function sameEditorBoundary(
  before: DesktopContextTargetFacts,
  current: DesktopContextTargetFacts,
): boolean {
  return (
    before.kind === current.kind &&
    before.inputType === current.inputType &&
    before.enabled === current.enabled &&
    before.readOnly === current.readOnly &&
    before.secret === current.secret
  );
}

function setNativeTextControlValue(
  element: HTMLInputElement | HTMLTextAreaElement,
  value: string,
): void {
  const prototype =
    element instanceof HTMLInputElement
      ? HTMLInputElement.prototype
      : HTMLTextAreaElement.prototype;
  const setter = Object.getOwnPropertyDescriptor(prototype, "value")?.set;
  if (setter === undefined) {
    throw new Error("Text control value setter is unavailable");
  }
  setter.call(element, value);
}

function autocompleteIsOneTimeCode(value: string): boolean {
  return value
    .toLowerCase()
    .split(/\s+/u)
    .includes("one-time-code");
}

function rangeWithin(element: HTMLElement): Range | null {
  const selection = window.getSelection();
  if (selection === null || selection.rangeCount === 0) return null;
  const range = selection.getRangeAt(0);
  return element.contains(range.commonAncestorContainer)
    ? range.cloneRange()
    : null;
}

function effectiveEditingHost(target: Element): HTMLElement | null {
  const candidate =
    target instanceof HTMLElement ? target : target.parentElement;
  if (candidate === null || !candidate.isContentEditable) return null;
  let host = candidate;
  while (host.parentElement?.isContentEditable) host = host.parentElement;
  return host;
}

function caretAtEnd(element: HTMLElement): Range {
  const range = document.createRange();
  range.selectNodeContents(element);
  range.collapse(false);
  return range;
}
