// The layout rules behind capture.mjs's `--wrap-report` (UI polish pass, 2026-10-22): one-line
// parts that wrap, a setting row whose control drops under its label, and cut text nobody can
// read in full. `collectLayoutCandidates` runs inside the page (serialized, so it is
// self-contained); everything else is pure and runs in Node, where wrap-rules.test.mjs checks it.

/**
 * Lines a run of text occupies, from its client rects (`{ top, bottom, width }`): rects that
 * overlap vertically by at least half the shorter one share a line. Empty rects (collapsed
 * white space) are ignored.
 */
export function countLines(rects) {
  const boxes = rects
    .filter((rect) => rect.width > 0.5 && rect.bottom - rect.top > 0.5)
    .sort((a, b) => a.top - b.top);
  let lines = 0;
  let lineTop = -Infinity;
  let lineBottom = -Infinity;
  for (const box of boxes) {
    const overlap = Math.min(lineBottom, box.bottom) - Math.max(lineTop, box.top);
    const shorter = Math.min(lineBottom - lineTop, box.bottom - box.top);
    if (lines > 0 && overlap >= shorter / 2) {
      lineTop = Math.min(lineTop, box.top);
      lineBottom = Math.max(lineBottom, box.bottom);
      continue;
    }
    lines += 1;
    lineTop = box.top;
    lineBottom = box.bottom;
  }
  return lines;
}

/** A setting row's control sits under its label: it starts at or below the label's bottom edge. */
export function controlBelowLabel(label, control) {
  return control.top >= label.bottom - 1;
}

/** The narrowest viewport at which a setting row must keep its control beside its label. */
export const ROW_STACK_BELOW_PX = 360;

/**
 * The defects among one page's candidates (`collectLayoutCandidates`'s output) at a viewport
 * `viewportWidth` px wide: `wrap` (a one-line part on more than one line), `row-drop` (a setting
 * row's control under its label at 360 px or wider) and `cut` (truncated text with neither a
 * tooltip nor a full accessible name).
 */
export function classifyCandidates(candidates, viewportWidth) {
  const defects = [];
  for (const candidate of candidates) {
    const base = {
      component: candidate.component,
      selector: candidate.selector,
      text: candidate.text,
      size: `${candidate.width}x${candidate.height}`,
    };
    if (candidate.type === "row") {
      if (viewportWidth >= ROW_STACK_BELOW_PX && controlBelowLabel(candidate.label, candidate.control)) {
        defects.push({ kind: "row-drop", category: "setting-row", ...base });
      }
      continue;
    }
    if (candidate.category !== null) {
      const lines = countLines(candidate.rects);
      if (lines > 1) defects.push({ kind: "wrap", category: candidate.category, lines, ...base });
    }
    if (candidate.cut && !candidate.tooltip && !candidate.fullName) {
      defects.push({ kind: "cut", category: candidate.category ?? "text", ...base });
    }
  }
  return defects;
}

/**
 * The truncated runs a tooltip or a full accessible name covers: not defects, but a list to
 * review, since our own copy should fit rather than end in an ellipsis.
 */
export function coveredCuts(candidates) {
  return candidates
    .filter((candidate) => candidate.type === "text" && candidate.cut && (candidate.tooltip || candidate.fullName))
    .map((candidate) => ({
      kind: "cut-covered",
      category: candidate.category ?? "text",
      component: candidate.component,
      selector: candidate.selector,
      text: candidate.text,
      size: `${candidate.width}x${candidate.height}`,
    }));
}

/**
 * Reads a capture case name (`scenario--route--look-scheme--locale--xScale--WxH`) back into its
 * look, locale and viewport.
 */
export function parseCaseName(name) {
  const parts = name.split("--");
  const viewport = parts.at(-1);
  const locale = parts.at(-3);
  const lookScheme = parts.at(-4) ?? "";
  const look = lookScheme.replace(/-(dark|light)$/u, "");
  return { scenario: parts[0], route: parts[1], look, locale, viewport };
}

/**
 * One deduplicated defect list: entries (`{ case, kind, category, component, selector, text,
 * size }`) grouped by kind, component and selector, each group with the looks, locales and
 * viewports it shows in, its case count and a few sample texts and cases; the largest first.
 */
export function groupDefects(entries) {
  const groups = new Map();
  for (const entry of entries) {
    const key = `${entry.kind}\t${entry.component}\t${entry.selector}`;
    let group = groups.get(key);
    if (group === undefined) {
      group = {
        kind: entry.kind,
        category: entry.category,
        component: entry.component,
        selector: entry.selector,
        count: 0,
        looks: new Set(),
        locales: new Set(),
        viewports: new Set(),
        texts: new Set(),
        cases: [],
      };
      groups.set(key, group);
    }
    const where = parseCaseName(entry.case);
    group.count += 1;
    group.looks.add(where.look);
    group.locales.add(where.locale);
    group.viewports.add(where.viewport);
    if (group.texts.size < 4) group.texts.add(entry.text);
    if (group.cases.length < 3 && !group.cases.includes(entry.case)) group.cases.push(entry.case);
  }
  return [...groups.values()]
    .map((group) => ({
      ...group,
      looks: [...group.looks].sort(),
      locales: [...group.locales].sort(),
      viewports: [...group.viewports].sort((a, b) => Number.parseInt(a, 10) - Number.parseInt(b, 10)),
      texts: [...group.texts],
    }))
    .sort((a, b) => b.count - a.count || a.component.localeCompare(b.component) || a.selector.localeCompare(b.selector));
}

/** Defect counts by kind and category, for the report's before/after table. */
export function countByCategory(entries) {
  const counts = {};
  for (const entry of entries) {
    const key = `${entry.kind}/${entry.category}`;
    counts[key] = (counts[key] ?? 0) + 1;
  }
  return Object.fromEntries(Object.entries(counts).sort(([a], [b]) => a.localeCompare(b)));
}

/** The grouped list as plain text, grouped again by component, for the work list. */
export function formatDefectList(groups) {
  const byComponent = new Map();
  for (const group of groups) {
    const list = byComponent.get(group.component) ?? [];
    list.push(group);
    byComponent.set(group.component, list);
  }
  const lines = [];
  for (const [component, list] of byComponent) {
    const total = list.reduce((sum, group) => sum + group.count, 0);
    lines.push(`## ${component} (${total})`);
    for (const group of list) {
      lines.push(
        `- ${group.kind}/${group.category} x${group.count}  ${group.selector}  ` +
          `[${group.locales.join(",")}] [${group.viewports.join(",")}] [${group.looks.join(",")}]`,
      );
      for (const text of group.texts) lines.push(`    "${text}"`);
      for (const name of group.cases) lines.push(`    ${name}`);
    }
    lines.push("");
  }
  return lines.join("\n");
}

/**
 * Runs in the page (serialized by capture.mjs, so it closes over nothing). Returns every text run
 * the one-line rule covers, every truncated text run and every setting row, with the geometry
 * `classifyCandidates` judges. One-line parts are found by role and `data-part`, or by an
 * explicit `data-single-line`; descriptions, paragraphs, toasts and `data-multiline` parts may
 * wrap. Rendered elements are checked whether or not they are scrolled into view.
 */
export function collectLayoutCandidates() {
  const MAX_TEXT = 60;
  const MULTILINE = [
    "p",
    "[data-multiline]",
    "[data-part*='description']",
    "[data-part*='hint']",
    "[data-part*='detail']",
    "[data-part*='caption']",
    "[data-part*='body']",
    "[data-part*='note']",
    "[data-part*='message']",
    "[data-part*='preview']",
    "[data-part*='summary']",
    "[data-part*='explain']",
    "[data-type='caption']",
    "[data-scope='toast']:is([data-part='title'], [data-part='text'])",
    "[data-scope='tooltip']",
    "[role='tooltip']",
  ].join(", ");
  const CATEGORIES = [
    ["explicit", "[data-single-line]"],
    ["button", "button, [role='button'], [data-scope='button'], [data-scope='icon-button']"],
    ["tab", "[role='tab']"],
    ["menu-item", "[role^='menuitem'], [role='option']"],
    ["segmented", "[data-scope='segmented'], [role='radio']:not(input)"],
    [
      "badge",
      "[data-scope='badge'], [data-type='badge'], [data-type='kicker'], [data-type='section-label'], " +
        ["badge", "tag", "chip", "pill"]
          .map((word) => `[data-part='${word}'], [data-part^='${word}-'], [data-part$='-${word}']`)
          .join(", "),
    ],
    [
      "title",
      "h1, h2, h3, h4, h5, h6, [role='heading'], [data-type$='title'], [data-part$='title'], " +
        "[data-part='heading']",
    ],
    ["nav", "[data-scope='nav-item'], nav a"],
    [
      "row-label",
      "[data-scope='settings-page'][data-part='row-heading'] > :is(label, span), " +
        "[data-setting-row-label], .mobile-settings-row-heading > :is(label, span)",
    ],
    ["name", "[data-part='name'], [data-part$='-name']"],
    ["label", "[data-part='label'], [data-part$='-label']"],
  ];
  const ROWS = "[data-scope='settings-page'][data-part='row'], .mobile-settings-row, [data-setting-row]";

  const depth = (from, to) => {
    let hops = 0;
    for (let node = from; node !== null && node !== to; node = node.parentElement) hops += 1;
    return hops;
  };
  const visible = (el) =>
    el.checkVisibility({ opacityProperty: true, visibilityProperty: true, contentVisibilityAuto: true });
  const box = (el) => {
    const rect = el.getBoundingClientRect();
    return { top: rect.top, bottom: rect.bottom, left: rect.left, right: rect.right };
  };
  const clean = (text) => text.replace(/\s+/gu, " ").trim();
  // The nearest named owner: a `data-scope` (with the element's own part when it has one) or a
  // feature class name, whichever comes first going up.
  const component = (el) => {
    for (let node = el; node !== null && node !== document.body; node = node.parentElement) {
      const scope = node.getAttribute("data-scope");
      if (scope !== null) return `${scope}/${el.getAttribute("data-part") ?? node.getAttribute("data-part") ?? ""}`;
      const named = typeof node.className === "string"
        ? node.className.split(/\s+/u).find((name) => name && !name.startsWith("hub-"))
        : undefined;
      if (named !== undefined) return `.${named}`;
    }
    return el.tagName.toLowerCase();
  };
  const selector = (el) => {
    const tag = el.tagName.toLowerCase();
    const part = el.getAttribute("data-part");
    const type = el.getAttribute("data-type");
    const role = el.getAttribute("role");
    const named = typeof el.className === "string"
      ? el.className.split(/\s+/u).find((name) => name && !name.startsWith("hub-"))
      : undefined;
    return `${tag}${part ? `[part=${part}]` : ""}${type ? `[type=${type}]` : ""}${role ? `[role=${role}]` : ""}${
      named ? `.${named}` : ""
    }`;
  };
  // A one-line category applies when its element is closer than any part allowed to wrap.
  const categoryOf = (el) => {
    let best = null;
    let bestDepth = Infinity;
    for (const [name, query] of CATEGORIES) {
      const match = el.closest(query);
      if (match === null) continue;
      const hops = depth(el, match);
      if (hops < bestDepth) {
        best = { name, match };
        bestDepth = hops;
      }
    }
    if (best === null) return null;
    const free = el.closest(MULTILINE);
    if (free !== null && depth(el, free) <= bestDepth) return null;
    return best.name;
  };
  const textRects = (el) => {
    const range = document.createRange();
    const inlineOnly = [...el.children].every((child) => getComputedStyle(child).display.startsWith("inline"));
    const rects = [];
    if (inlineOnly) {
      range.selectNodeContents(el);
      for (const rect of range.getClientRects()) rects.push(rect);
    } else {
      for (const node of el.childNodes) {
        if (node.nodeType !== 3 || node.textContent.trim() === "") continue;
        range.selectNodeContents(node);
        for (const rect of range.getClientRects()) rects.push(rect);
      }
    }
    // Vertical text (a poster's side tag) runs its lines side by side: they count across.
    if (getComputedStyle(el).writingMode.startsWith("vertical")) {
      return rects.map((rect) => ({ top: rect.left, bottom: rect.right, width: rect.height }));
    }
    return rects.map((rect) => ({ top: rect.top, bottom: rect.bottom, width: rect.width }));
  };
  const isCut = (el) => {
    const css = getComputedStyle(el);
    if (css.textOverflow === "ellipsis" && el.scrollWidth > el.clientWidth + 0.5) return true;
    const clamp = css.webkitLineClamp;
    return clamp !== "none" && clamp !== "" && el.scrollHeight > el.clientHeight + 1;
  };
  // The element showing an ellipsis may be the text's parent (a clipping wrapper).
  const cutHost = (el) => {
    for (let node = el, hops = 0; node !== null && hops < 3; node = node.parentElement, hops += 1) {
      if (isCut(node)) return node;
    }
    return null;
  };
  // An anchor's own tooltip, or the app-wide truncation tooltip (TruncationTooltipHost), which
  // reaches any clipped run the pointer can rest on.
  const appTooltips = document.documentElement.hasAttribute("data-truncation-tooltips");
  const hasTooltip = (el) => {
    for (let node = el, hops = 0; node !== null && hops < 8; node = node.parentElement, hops += 1) {
      if (node.hasAttribute("data-tooltip")) return true;
    }
    return appTooltips && getComputedStyle(el).pointerEvents !== "none";
  };
  // Names compare without case or marks in any locale: a Turkish page lowercases I to a dotless i,
  // and a name may carry a dotted capital I where its accessible name does not.
  const fold = (value) =>
    clean(value).normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase().replace(/\u0131/gu, "i");
  const hasFullName = (el, text) => {
    const wanted = fold(text);
    for (let node = el, hops = 0; node !== null && hops < 8; node = node.parentElement, hops += 1) {
      const name = node.getAttribute("aria-label") ?? node.getAttribute("title");
      if (name !== null && fold(name).includes(wanted)) return true;
    }
    // A decorative caption beside its control (a switcher beacon's name under the beacon): the
    // control a few levels up carries the full name, and shows it on hover.
    for (let node = el.parentElement, hops = 0; node !== null && hops < 3; node = node.parentElement, hops += 1) {
      for (const control of node.querySelectorAll("button[aria-label], a[aria-label], [role='button'][aria-label]")) {
        if (fold(control.getAttribute("aria-label")).includes(wanted)) return true;
      }
    }
    return false;
  };

  const found = [];
  const seen = new Set();
  for (const el of document.body.querySelectorAll("*")) {
    if (!(el instanceof HTMLElement) || el.closest("[inert], [hidden], .hub-visually-hidden")) continue;
    const ownText = [...el.childNodes].some((node) => node.nodeType === 3 && node.textContent.trim() !== "");
    if (!ownText || !visible(el)) continue;
    const rect = el.getBoundingClientRect();
    if (rect.width <= 1 || rect.height <= 1) continue;
    const category = categoryOf(el);
    const host = cutHost(el);
    if (category === null && host === null) continue;
    // An inline child of an already-measured run shares its lines.
    if (seen.has(el.parentElement) && getComputedStyle(el).display.startsWith("inline")) continue;
    seen.add(el);
    const text = clean(el.textContent);
    found.push({
      type: "text",
      category,
      component: component(el),
      selector: selector(el),
      text: text.slice(0, MAX_TEXT),
      width: Math.round(rect.width),
      height: Math.round(rect.height),
      rects: category === null ? [] : textRects(el),
      cut: host !== null,
      tooltip: host !== null && hasTooltip(host),
      fullName: host !== null && hasFullName(host, text),
    });
  }
  for (const row of document.body.querySelectorAll(ROWS)) {
    if (row.closest("[inert], [hidden]") || !visible(row) || row.hasAttribute("data-row-stacked")) continue;
    const label = row.querySelector(":scope > [data-row-part='label']") ?? row.firstElementChild;
    const control = row.querySelector(":scope > [data-row-part='control']") ?? row.lastElementChild;
    if (label === null || control === null || label === control || !visible(control)) continue;
    const rect = row.getBoundingClientRect();
    found.push({
      type: "row",
      category: "setting-row",
      component: component(row),
      selector: selector(row),
      text: clean(label.textContent).slice(0, MAX_TEXT),
      width: Math.round(rect.width),
      height: Math.round(rect.height),
      label: box(label),
      control: box(control),
    });
  }
  return found;
}

/**
 * Runs in the page (serialized, so it closes over nothing): every wrapping flex row whose items
 * actually lay out on more than one line. A row that puts an action under its title only when
 * the title is long is the "sometimes under, sometimes beside" the one-line rules forbid; a list
 * of chips that flows onto more lines is not. capture.mjs's `--flex-wrap-report` lists them by
 * component for review.
 */
export function collectWrappedRows() {
  const found = [];
  for (const el of document.body.querySelectorAll("*")) {
    if (!(el instanceof HTMLElement) || el.closest("[inert], [hidden], .hub-visually-hidden")) continue;
    const css = getComputedStyle(el);
    if (!css.display.endsWith("flex") || css.flexWrap === "nowrap" || css.flexDirection.startsWith("column")) continue;
    if (!el.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
    const items = [...el.children].filter((child) => {
      const style = getComputedStyle(child);
      const box = child.getBoundingClientRect();
      return style.position !== "absolute" && style.position !== "fixed" && box.width > 0 && box.height > 0;
    });
    if (items.length < 2) continue;
    // Items of different heights centered on one line overlap vertically; a wrapped item starts
    // below the bottom of the line before it.
    const boxes = items.map((item) => item.getBoundingClientRect()).sort((a, b) => a.top - b.top);
    const lines = [];
    for (const box of boxes) {
      const line = lines.at(-1);
      if (line !== undefined && box.top < line.bottom - 1) line.bottom = Math.max(line.bottom, box.bottom);
      else lines.push({ bottom: box.bottom });
    }
    if (lines.length < 2) continue;
    const scope = el.closest("[data-scope]");
    const named = typeof el.className === "string"
      ? el.className.split(/\s+/u).find((name) => name && !name.startsWith("hub-"))
      : undefined;
    const part = el.getAttribute("data-part");
    const rect = el.getBoundingClientRect();
    found.push({
      kind: "flex-wrap",
      category: `${items.length}-items-${lines.length}-lines`,
      component: el.hasAttribute("data-scope")
        ? `${el.getAttribute("data-scope")}/${part ?? ""}`
        : named !== undefined ? `.${named}` : scope !== null ? `${scope.getAttribute("data-scope")}/${scope.getAttribute("data-part") ?? ""}` : el.tagName.toLowerCase(),
      selector: `${el.tagName.toLowerCase()}${part ? `[part=${part}]` : ""}${named ? `.${named}` : ""}`,
      text: el.textContent.replace(/\s+/gu, " ").trim().slice(0, 60),
      size: `${Math.round(rect.width)}x${Math.round(rect.height)}`,
    });
  }
  return found;
}

/**
 * Runs in the page (serialized, so it closes over nothing): every visible control a finger
 * presses whose box is under 44 px either way (the phone's hit-target floor), unless a larger
 * control holds it or it is a link inside running text. capture.mjs's `--target-report` lists
 * them by component for review.
 */
export function collectSmallTargets() {
  const MIN = 44;
  const CONTROL =
    "button, a[href], input:not([type='hidden']), select, textarea, [role='button'], [role='tab'], " +
    "[role='switch'], [role='checkbox'], [role='radio'], [role^='menuitem'], [role='option'], [role='link']";
  const found = [];
  for (const el of document.body.querySelectorAll(CONTROL)) {
    if (!(el instanceof HTMLElement) || el.closest("[inert], [hidden], [aria-hidden='true']")) continue;
    if (!el.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
    const box = el.getBoundingClientRect();
    if (box.width === 0 || box.height === 0 || (box.width >= MIN && box.height >= MIN)) continue;
    // A native input drawn by its label, a link in a sentence, or a control inside a bigger one.
    if (el instanceof HTMLInputElement && el.labels !== null && el.labels.length > 0) {
      const label = el.labels[0].getBoundingClientRect();
      if (label.width >= MIN && label.height >= MIN) continue;
    }
    // A text or number field focuses its input on a press anywhere in the field's box.
    const field = el instanceof HTMLInputElement ? el.closest("[data-scope$='-field'][data-part='control']") : null;
    if (field !== null) {
      const outer = field.getBoundingClientRect();
      if (outer.width >= MIN && outer.height >= MIN) continue;
    }
    if (el.tagName === "A" && el.closest("p, li > span, [data-type='body']") !== null) continue;
    let held = false;
    for (let node = el.parentElement; node !== null && node !== document.body; node = node.parentElement) {
      if (!node.matches(CONTROL)) continue;
      const outer = node.getBoundingClientRect();
      if (outer.width >= MIN && outer.height >= MIN) held = true;
      break;
    }
    if (held) continue;
    const scope = el.closest("[data-scope]");
    const named = typeof el.className === "string"
      ? el.className.split(/\s+/u).find((name) => name && !name.startsWith("hub-"))
      : undefined;
    const part = el.getAttribute("data-part");
    found.push({
      kind: "small-target",
      category: el.getAttribute("role") ?? el.tagName.toLowerCase(),
      component: scope !== null ? `${scope.getAttribute("data-scope")}/${scope.getAttribute("data-part") ?? ""}` : named !== undefined ? `.${named}` : el.tagName.toLowerCase(),
      selector: `${el.tagName.toLowerCase()}${part ? `[part=${part}]` : ""}${named ? `.${named}` : ""}`,
      text: (el.getAttribute("aria-label") ?? el.textContent ?? "").replace(/\s+/gu, " ").trim().slice(0, 60),
      size: `${Math.round(box.width)}x${Math.round(box.height)}`,
    });
  }
  return found;
}

/**
 * Runs in the page (serialized, so it closes over nothing): every visible empty field whose
 * placeholder does not sit on one line. The placeholder's own computed style (font, letter
 * spacing, case, white space, word breaking) sizes its text against the field's content box: a
 * textarea's placeholder that wraps is a defect (`mid-word` when it breaks inside a word), and a
 * placeholder clipped without an ellipsis (an input, or a textarea's `nowrap` placeholder) is one
 * too (`clip`). capture.mjs's `--placeholder-report` lists them.
 */
export function collectPlaceholders() {
  const found = [];
  const context = document.createElement("canvas").getContext("2d");
  const fields = document.body.querySelectorAll("input[placeholder], textarea[placeholder]");
  for (const el of fields) {
    if (el.value !== "" || el.placeholder.trim() === "") continue;
    if (el.closest("[inert], [hidden], [aria-hidden='true']")) continue;
    if (!el.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
    const box = el.getBoundingClientRect();
    if (box.width < 2 || box.height < 2) continue;
    const css = getComputedStyle(el);
    const placeholder = getComputedStyle(el, "::placeholder");
    const lang = el.closest("[lang]")?.getAttribute("lang") ?? undefined;
    const raw = el.placeholder.replace(/\s+/gu, " ").trim();
    const text = placeholder.textTransform === "uppercase" ? raw.toLocaleUpperCase(lang)
      : placeholder.textTransform === "lowercase" ? raw.toLocaleLowerCase(lang) : raw;
    const { fontStyle, fontWeight, fontSize, fontFamily } = placeholder;
    context.font = `${fontStyle} ${fontWeight} ${fontSize} ${fontFamily}`;
    const { letterSpacing } = placeholder;
    context.letterSpacing = letterSpacing === "normal" ? "0px" : letterSpacing;
    const width = context.measureText(text).width;
    const padding = parseFloat(css.paddingLeft) + parseFloat(css.paddingRight);
    const available = el.clientWidth - padding;
    if (width <= available + 1) continue;
    let category;
    const input = el instanceof HTMLInputElement;
    const oneLine = input || /^(nowrap|pre)$/u.test(placeholder.whiteSpace);
    if (oneLine) {
      if (input && css.textOverflow === "ellipsis") continue;
      category = "clip";
    } else {
      const { wordBreak, lineBreak, overflowWrap } = placeholder;
      const anywhere =
        wordBreak === "break-all" || lineBreak === "anywhere" || overflowWrap === "anywhere";
      const widest = Math.max(...text.split(" ").map((word) => context.measureText(word).width));
      category = anywhere || widest > available + 1 ? "mid-word" : "wrap";
    }
    const scope = el.closest("[data-scope]");
    const part = el.getAttribute("data-part");
    found.push({
      kind: "placeholder",
      category,
      component: scope !== null
        ? `${scope.getAttribute("data-scope")}/${scope.getAttribute("data-part") ?? ""}`
        : el.tagName.toLowerCase(),
      selector: `${el.tagName.toLowerCase()}${part ? `[part=${part}]` : ""}`,
      text: raw.slice(0, 60),
      size: `${Math.round(width)}/${Math.round(available)}px`,
    });
  }
  return found;
}
