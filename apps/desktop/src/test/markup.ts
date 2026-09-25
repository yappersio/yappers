// Markup test helpers (design-system 6.6; plan 5.2, P1B's published contract
// for every package's component tests): assert on the HTML string a
// component's view renders with `renderToStaticMarkup`, by role, accessible
// name and `data-*`, never by tag or class name. No DOM and no new test
// dependency: renderToStaticMarkup's output is well-formed markup from a
// known JSX source, so a small self-contained tokenizer is enough -- it does
// not need to handle malformed HTML or browser quirks.

export interface MarkupNode {
  /** The lowercase tag name, or "#text" for a text run. */
  readonly tag: string;
  readonly attrs: Readonly<Record<string, string>>;
  readonly children: readonly MarkupNode[];
  readonly parent: MarkupNode | null;
  /** Only on a "#text" node. */
  readonly text?: string;
}

// ---------------------------------------------------------------------------
// Tokenizing and tree building.

const VOID_TAGS = new Set([
  "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta",
  "param", "source", "track", "wbr",
]);

const NAMED_ENTITIES: Readonly<Record<string, string>> = {
  amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: "\u00a0",
};

function decodeEntities(text: string): string {
  return text.replace(/&(#x[0-9a-fA-F]+|#\d+|[a-zA-Z]+);/gu, (match, code: string) => {
    if (code[0] === "#") {
      const isHex = code[1] === "x" || code[1] === "X";
      const codePoint = isHex ? parseInt(code.slice(2), 16) : parseInt(code.slice(1), 10);
      return Number.isFinite(codePoint) ? String.fromCodePoint(codePoint) : match;
    }
    return NAMED_ENTITIES[code] ?? match;
  });
}

function parseAttrs(raw: string): Record<string, string> {
  const attrs: Record<string, string> = {};
  const pattern = /([a-zA-Z_:][-a-zA-Z0-9_:.]*)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`/]+)))?/gu;
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(raw)) !== null) {
    const [, name, dq, sq, bare] = match;
    if (name === "/") continue;
    const value = dq ?? sq ?? bare ?? "";
    attrs[name] = decodeEntities(value);
  }
  return attrs;
}

type RawToken =
  | { readonly type: "open"; readonly tag: string; readonly attrs: Record<string, string>; readonly selfClose: boolean }
  | { readonly type: "close"; readonly tag: string }
  | { readonly type: "text"; readonly text: string };

function tokenize(html: string): RawToken[] {
  const tokens: RawToken[] = [];
  const len = html.length;
  let i = 0;
  while (i < len) {
    if (html[i] === "<") {
      if (html.startsWith("<!--", i)) {
        const end = html.indexOf("-->", i + 4);
        i = end === -1 ? len : end + 3;
        continue;
      }
      if (html[i + 1] === "/") {
        const end = html.indexOf(">", i);
        if (end === -1) break;
        tokens.push({ type: "close", tag: html.slice(i + 2, end).trim().toLowerCase() });
        i = end + 1;
        continue;
      }
      if (/[A-Za-z]/u.test(html[i + 1] ?? "")) {
        let j = i + 1;
        while (j < len && /[A-Za-z0-9:-]/u.test(html[j])) j++;
        const tag = html.slice(i + 1, j).toLowerCase();
        let k = j;
        let quote: '"' | "'" | null = null;
        while (k < len) {
          const c = html[k];
          if (quote !== null) {
            if (c === quote) quote = null;
          } else if (c === '"' || c === "'") {
            quote = c;
          } else if (c === ">") {
            break;
          }
          k++;
        }
        const rawAttrs = html.slice(j, k);
        tokens.push({
          type: "open",
          tag,
          attrs: parseAttrs(rawAttrs),
          selfClose: /\/\s*$/u.test(rawAttrs) || VOID_TAGS.has(tag),
        });
        i = k + 1;
        continue;
      }
    }
    let j = i;
    while (j < len && html[j] !== "<") j++;
    const text = decodeEntities(html.slice(i, j));
    if (text.length > 0) tokens.push({ type: "text", text });
    i = j;
  }
  return tokens;
}

function buildTree(tokens: readonly RawToken[]): MarkupNode {
  const root: MarkupNode = { tag: "#root", attrs: {}, children: [], parent: null };
  const stack: MarkupNode[] = [root];
  for (const token of tokens) {
    const top = stack[stack.length - 1];
    const mutableChildren = top.children as MarkupNode[];
    if (token.type === "text") {
      mutableChildren.push({ tag: "#text", attrs: {}, children: [], parent: top, text: token.text });
      continue;
    }
    if (token.type === "open") {
      const node: MarkupNode = { tag: token.tag, attrs: token.attrs, children: [], parent: top };
      mutableChildren.push(node);
      if (!token.selfClose) stack.push(node);
      continue;
    }
    // A close tag: pop back to its matching open tag, tolerant of a stray or
    // mismatched close (renderToStaticMarkup never emits one, but a hand-built
    // test fixture might).
    for (let index = stack.length - 1; index > 0; index--) {
      if (stack[index].tag === token.tag) {
        stack.length = index;
        break;
      }
    }
  }
  return root;
}

/** Parses `html` (as from `renderToStaticMarkup`) into a queryable tree. */
export function parseMarkup(html: string): MarkupNode {
  return buildTree(tokenize(html));
}

// ---------------------------------------------------------------------------
// Traversal.

function findFirst(node: MarkupNode, predicate: (node: MarkupNode) => boolean): MarkupNode | null {
  if (node.tag !== "#text" && predicate(node)) return node;
  for (const child of node.children) {
    const found = findFirst(child, predicate);
    if (found !== null) return found;
  }
  return null;
}

function findAll(node: MarkupNode, predicate: (node: MarkupNode) => boolean, out: MarkupNode[]): void {
  if (node.tag !== "#text" && predicate(node)) out.push(node);
  for (const child of node.children) findAll(child, predicate, out);
}

/** The concatenated text of every descendant text node. */
export function textContent(node: MarkupNode): string {
  if (node.tag === "#text") return node.text ?? "";
  let out = "";
  for (const child of node.children) out += textContent(child);
  return out;
}

function findById(root: MarkupNode, id: string): MarkupNode | null {
  return findFirst(root, (node) => node.attrs.id === id);
}

const IMPLICIT_ROLES: Readonly<Record<string, string>> = {
  button: "button",
  h1: "heading", h2: "heading", h3: "heading", h4: "heading", h5: "heading", h6: "heading",
  ul: "list", ol: "list", li: "listitem",
  article: "article", aside: "complementary", nav: "navigation", main: "main",
  table: "table", tr: "row", td: "cell", th: "columnheader",
  fieldset: "group",
  textarea: "textbox",
  hr: "separator",
  dialog: "dialog",
  progress: "progressbar",
};

/** Elements that scope a `header` or `footer` (HTML-AAM): inside one, neither is a landmark. */
const SECTIONING_TAGS = new Set(["article", "aside", "main", "nav", "section"]);

function hasNameAttribute(node: MarkupNode): boolean {
  return (node.attrs["aria-label"] ?? "").trim().length > 0 || (node.attrs["aria-labelledby"] ?? "").trim().length > 0;
}

function insideSectioning(node: MarkupNode): boolean {
  for (let ancestor = node.parent; ancestor !== null; ancestor = ancestor.parent) {
    if (SECTIONING_TAGS.has(ancestor.tag)) return true;
  }
  return false;
}

/**
 * The element's implicit or explicit WAI-ARIA role (HTML-AAM), or `null`
 * when it has none: `header` and `footer` are banner and contentinfo only
 * outside sectioning content, `section` is a region only when it is named,
 * and an `img` with an empty `alt` is presentational.
 */
export function roleOf(node: MarkupNode): string | null {
  const explicit = node.attrs.role;
  if (explicit !== undefined && explicit.length > 0) return explicit;
  switch (node.tag) {
    case "a":
      return node.attrs.href !== undefined ? "link" : null;
    case "input": {
      const type = (node.attrs.type ?? "text").toLowerCase();
      if (type === "checkbox") return "checkbox";
      if (type === "radio") return "radio";
      if (type === "search") return "searchbox";
      return "textbox";
    }
    case "header":
      return insideSectioning(node) ? null : "banner";
    case "footer":
      return insideSectioning(node) ? null : "contentinfo";
    case "section":
      return hasNameAttribute(node) ? "region" : null;
    case "img":
      return node.attrs.alt === "" ? "presentation" : "img";
    default:
      return IMPLICIT_ROLES[node.tag] ?? null;
  }
}

const LABELABLE_TAGS = new Set(["input", "textarea", "select"]);

function isHidden(node: MarkupNode): boolean {
  return node.attrs["aria-hidden"] === "true" || "hidden" in node.attrs;
}

/**
 * A node's text alternative as accname 1.2 computes it for a node reached by
 * reference or by recursion: its `aria-label` (step 2C), else an image's
 * `alt` (2D), else its content (2F), where every descendant hidden from
 * assistive technology contributes nothing (2A) and every other descendant
 * contributes its own text alternative, so an `<svg role="img"
 * aria-label="Delivered">` inside a description reads "Delivered". Text
 * alternatives from attributes are set apart by spaces, as Chromium does.
 * The node itself is read even when hidden, so a hidden element referenced
 * by `aria-labelledby` still names.
 */
function textAlternativeOf(node: MarkupNode): string {
  if (node.tag === "#text") return node.text ?? "";
  const label = (node.attrs["aria-label"] ?? "").trim();
  if (label.length > 0) return ` ${label} `;
  if (node.tag === "img" && node.attrs.alt !== undefined) return ` ${node.attrs.alt} `;
  return contentTextOf(node);
}

/** The concatenated text alternatives of a node's visible children (accname 2F). */
function contentTextOf(node: MarkupNode): string {
  let out = "";
  for (const child of node.children) {
    if (child.tag !== "#text" && isHidden(child)) continue;
    out += textAlternativeOf(child);
  }
  return out;
}

/** The whitespace-collapsed text alternative of every id in an id-reference list. */
function referencedText(ids: string, root: MarkupNode): string {
  return ids
    .split(/\s+/u)
    .map((id) => {
      const target = id.length > 0 ? findById(root, id) : null;
      return target !== null ? collapse(textAlternativeOf(target)) : "";
    })
    .filter((text) => text.length > 0)
    .join(" ");
}

function collapse(text: string): string {
  return text.replace(/\s+/gu, " ").trim();
}

/** A `<label for="id">` by explicit id, else the nearest ancestor `<label>` (implicit wrapping). */
function associatedLabelText(node: MarkupNode, root: MarkupNode): string | undefined {
  const id = node.attrs.id;
  if (id !== undefined && id.length > 0) {
    const explicit = findFirst(root, (candidate) => candidate.tag === "label" && candidate.attrs.for === id);
    if (explicit !== null) return collapse(contentTextOf(explicit));
  }
  for (let ancestor = node.parent; ancestor !== null; ancestor = ancestor.parent) {
    if (ancestor.tag === "label") return collapse(contentTextOf(ancestor));
  }
  return undefined;
}

/**
 * A pragmatic accessible name, in accname order: the text of every id in
 * `aria-labelledby`, else `aria-label`, else an associated `<label>`
 * (explicit `for`/`id`, or implicit wrapping), else an image's `alt`, else
 * the element's own content. Content hidden from assistive technology never
 * contributes; a descendant contributes its own text alternative (its
 * `aria-label` or `alt` before its text). Good enough for assertions on
 * Hub's own markup, not a full accname-1.2 implementation (it does not, for
 * example, skip a control's own value).
 */
export function accessibleNameOf(node: MarkupNode, root: MarkupNode): string | undefined {
  const labelledBy = node.attrs["aria-labelledby"];
  if (labelledBy !== undefined && labelledBy.trim().length > 0) {
    const named = referencedText(labelledBy, root);
    if (named.length > 0) return named;
  }
  const label = node.attrs["aria-label"];
  if (label !== undefined && label.trim().length > 0) return label.trim();
  if (LABELABLE_TAGS.has(node.tag)) {
    const labelText = associatedLabelText(node, root);
    if (labelText !== undefined && labelText.length > 0) return labelText;
  }
  if (node.tag === "img" && node.attrs.alt !== undefined) {
    const alt = collapse(node.attrs.alt);
    return alt.length > 0 ? alt : undefined;
  }
  const own = collapse(contentTextOf(node));
  return own.length > 0 ? own : undefined;
}

/**
 * The accessible description of a node: the text alternative of every id in
 * its `aria-describedby` (each referenced node's descendants contribute their
 * own text alternatives, as for a name), or `undefined`.
 */
export function accessibleDescriptionOf(node: MarkupNode, root: MarkupNode): string | undefined {
  const describedBy = node.attrs["aria-describedby"];
  if (describedBy === undefined) return undefined;
  const text = referencedText(describedBy, root);
  return text.length > 0 ? text : undefined;
}

// ---------------------------------------------------------------------------
// The published contract (plan 5.2).

/** The first element with `role` (and, if given, that accessible `name`), or `null`. */
export function byRole(html: string, role: string, name?: string): MarkupNode | null {
  const root = parseMarkup(html);
  const matches: MarkupNode[] = [];
  findAll(root, (node) => roleOf(node) === role, matches);
  if (name === undefined) return matches[0] ?? null;
  return matches.find((node) => accessibleNameOf(node, root) === name) ?? null;
}

/** The accessible description of the first element with `role` and accessible `name`, or `undefined`. */
export function describedBy(html: string, role: string, name: string): string | undefined {
  const root = parseMarkup(html);
  const matches: MarkupNode[] = [];
  findAll(root, (node) => roleOf(node) === role, matches);
  const node = matches.find((candidate) => accessibleNameOf(candidate, root) === name);
  return node === undefined ? undefined : accessibleDescriptionOf(node, root);
}

/** How many elements have `role`. */
export function countRole(html: string, role: string): number {
  const root = parseMarkup(html);
  const matches: MarkupNode[] = [];
  findAll(root, (node) => roleOf(node) === role, matches);
  return matches.length;
}

function ariaFlag(html: string, attribute: string, name: string): boolean {
  const root = parseMarkup(html);
  const node = findFirst(root, (candidate) => attribute in candidate.attrs && accessibleNameOf(candidate, root) === name);
  return node !== null && node.attrs[attribute] === "true";
}

const NATIVE_CHECKABLE_TYPES = new Set(["checkbox", "radio"]);

/**
 * Whether the checkbox, radio or switch named `name` is checked. A custom
 * ARIA widget (role="radio" cards, a role="switch" that is not a native
 * input) exposes this as `aria-checked="true"`; a real `<input
 * type="checkbox"|"radio">` (Hub's own checkbox, radio and switch, which
 * stay native inputs under a styled control) exposes it as the native
 * boolean `checked` attribute instead, which is what the browser actually
 * computes `aria-checked` from.
 */
export function isChecked(html: string, name: string): boolean {
  const root = parseMarkup(html);
  const node = findFirst(root, (candidate) => {
    if (accessibleNameOf(candidate, root) !== name) return false;
    if ("aria-checked" in candidate.attrs) return true;
    return candidate.tag === "input" && NATIVE_CHECKABLE_TYPES.has((candidate.attrs.type ?? "").toLowerCase());
  });
  if (node === null) return false;
  if ("aria-checked" in node.attrs) return node.attrs["aria-checked"] === "true";
  return "checked" in node.attrs;
}

/** Whether the toggle button named `name` is pressed (`aria-pressed="true"`). */
export function isPressed(html: string, name: string): boolean {
  return ariaFlag(html, "aria-pressed", name);
}

/** Whether the option, tab or row named `name` is selected (`aria-selected="true"`). */
export function isSelected(html: string, name: string): boolean {
  return ariaFlag(html, "aria-selected", name);
}

/** Whether the disclosure, trigger or combobox named `name` is expanded (`aria-expanded="true"`). */
export function isExpanded(html: string, name: string): boolean {
  return ariaFlag(html, "aria-expanded", name);
}

/**
 * The `data-value` of every `role="option"` inside the listbox named
 * `listboxName` (design-system 6.16: "options expose `data-value` so markup
 * tests can assert values without native `<option>`"). Empty when no such
 * listbox exists.
 */
export function optionValues(html: string, listboxName: string): string[] {
  const root = parseMarkup(html);
  const listbox = findFirst(root, (node) => roleOf(node) === "listbox" && accessibleNameOf(node, root) === listboxName);
  if (listbox === null) return [];
  const options: MarkupNode[] = [];
  findAll(listbox, (node) => roleOf(node) === "option", options);
  return options
    .map((option) => option.attrs["data-value"])
    .filter((value): value is string => value !== undefined);
}

/** Whether an element with `data-scope="scope"` and `data-part="part"` exists. */
export function hasPart(html: string, scope: string, part: string): boolean {
  const root = parseMarkup(html);
  return findFirst(root, (node) => node.attrs["data-scope"] === scope && node.attrs["data-part"] === part) !== null;
}
