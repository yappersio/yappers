// The rule behind capture.mjs's `--clip-report` (descender pass, 2026-10-24): text whose glyphs a
// box clips on the block axis. A one-line part that truncates (`overflow: hidden` with an
// ellipsis) clips its content at its padding box, so with a tight `line-height` (`1`, or a pixel
// value under the font's content area) and no block padding the tails of g, y, ğ, ş and ç, or the
// dot of İ, fall outside the box and are cut off.

/**
 * Runs in the page (serialized by capture.mjs, so it closes over nothing). For every visible text
 * run under a box that clips on the block axis (`overflow-y` other than `visible`, or paint
 * containment, on the run's parent or an ancestor that is its containing block), finds the
 * run's baseline from its Range rects and the font's ascent, and each glyph's ink from canvas
 * `TextMetrics` (`actualBoundingBoxAscent`/`Descent`, in the run's own font and text transform).
 * A glyph shown inside the box horizontally (before an ellipsis) whose ink runs past the box's
 * top or bottom edge by more than half a pixel is cut. Lines whose baseline lies outside the box
 * are hidden on purpose (a line clamp's later lines, a collapsed panel), and a scroll container
 * that scrolls ends the walk (text at its edge is scrolled, not cut); text whose ink fits is never
 * reported. One entry per text run: the deepest cut, the box that cuts it, and the glyphs cut.
 */
export function collectClippedInk() {
  const MAX_TEXT = 60;
  /** Ink past the clip edge, in CSS px, that counts as cut (antialiasing alone stays under it). */
  const MIN_CUT = 0.5;
  /** Ancestors above a run's parent checked for a clip. */
  const MAX_HOPS = 8;
  /**
   * The size glyph ink is measured at, then scaled to the run's size: Chromium reports a glyph's
   * ink bounds in whole pixels, rounded out, which at 11 px is up to a pixel too deep.
   */
  const INK_REFERENCE_PX = 200;
  const STRETCH = [
    [50, "ultra-condensed"],
    [62.5, "extra-condensed"],
    [75, "condensed"],
    [87.5, "semi-condensed"],
    [100, "normal"],
    [112.5, "semi-expanded"],
    [125, "expanded"],
    [150, "extra-expanded"],
    [200, "ultra-expanded"],
  ];

  const context = document.createElement("canvas").getContext("2d");
  const segmenter = new Intl.Segmenter(undefined, { granularity: "grapheme" });
  const styles = new Map();
  const style = (el) => {
    let css = styles.get(el);
    if (css === undefined) {
      css = getComputedStyle(el);
      styles.set(el, css);
    }
    return css;
  };
  const clean = (text) => text.replace(/\s+/gu, " ").trim();
  const firstClass = (el) =>
    typeof el.className === "string"
      ? el.className.split(/\s+/u).find((name) => name && !name.startsWith("hub-"))
      : undefined;
  // The nearest named owner, as wrap-rules.mjs's collectLayoutCandidates names it.
  const component = (el) => {
    for (let node = el; node !== null && node !== document.body; node = node.parentElement) {
      const scope = node.getAttribute("data-scope");
      if (scope !== null) return `${scope}/${el.getAttribute("data-part") ?? node.getAttribute("data-part") ?? ""}`;
      const named = firstClass(node);
      if (named !== undefined) return `.${named}`;
    }
    return el.tagName.toLowerCase();
  };
  const selector = (el) => {
    const part = el.getAttribute("data-part");
    const type = el.getAttribute("data-type");
    const role = el.getAttribute("role");
    const named = firstClass(el);
    return `${el.tagName.toLowerCase()}${part ? `[part=${part}]` : ""}${type ? `[type=${type}]` : ""}${
      role ? `[role=${role}]` : ""
    }${named ? `.${named}` : ""}`;
  };

  // Fonts: the canvas draws with the run's own face, so its metrics match the page's layout
  // (the Range rect's top plus the font's ascent at the run's size is the baseline the line was
  // set on). A face is the computed style, caps, weight, width and family, without the size.
  const faceOf = (css) => {
    const stretch = Number.parseFloat(css.fontStretch);
    const nearest = Number.isFinite(stretch)
      ? STRETCH.reduce((best, entry) =>
          (Math.abs(entry[0] - stretch) < Math.abs(best[0] - stretch) ? entry : best))[1]
      : "normal";
    return [css.fontStyle, css.fontVariantCaps, css.fontWeight, nearest, css.fontFamily].join("\u0000");
  };
  let currentFont = null;
  const useFont = (face, sizePx) => {
    const key = `${face}\u0000${sizePx}`;
    if (key === currentFont) return;
    const [fontStyle, caps, weight, stretch, family] = face.split("\u0000");
    context.font = `${fontStyle} ${weight} ${sizePx}px ${family}`;
    if ("fontStretch" in context) context.fontStretch = stretch;
    if ("fontVariantCaps" in context) context.fontVariantCaps = caps === "normal" ? "normal" : caps;
    currentFont = key;
  };
  const fonts = new Map();
  const fontMetrics = (face, sizePx) => {
    const key = `${face}\u0000${sizePx}`;
    let metrics = fonts.get(key);
    if (metrics === undefined) {
      useFont(face, sizePx);
      const measured = context.measureText("x");
      metrics = {
        ascent: measured.fontBoundingBoxAscent,
        descent: measured.fontBoundingBoxDescent,
        ellipsis: context.measureText("…").width,
      };
      fonts.set(key, metrics);
    }
    return metrics;
  };
  // A glyph's ink above and below the baseline, per pixel of font size.
  const inks = new Map();
  const inkOf = (face, glyph) => {
    const id = `${face}\u0001${glyph}`;
    let ink = inks.get(id);
    if (ink === undefined) {
      useFont(face, INK_REFERENCE_PX);
      const measured = context.measureText(glyph);
      ink = {
        up: measured.actualBoundingBoxAscent / INK_REFERENCE_PX,
        down: measured.actualBoundingBoxDescent / INK_REFERENCE_PX,
      };
      inks.set(id, ink);
    }
    return ink;
  };
  // The glyph the page draws for a grapheme under the run's text transform, in its language
  // (a Turkish i uppercases to İ, whose dot rises above the cap height).
  const transformed = (glyph, css, lang, wordStart) => {
    if (css.textTransform === "uppercase") return glyph.toLocaleUpperCase(lang);
    if (css.textTransform === "lowercase") return glyph.toLocaleLowerCase(lang);
    if (css.textTransform === "capitalize" && wordStart) return glyph.toLocaleUpperCase(lang);
    return glyph;
  };

  // The boxes that clip `el`'s text on the block axis: its own padding box when it clips, then
  // each clipping ancestor it is laid out in (an absolutely positioned box escapes the clips
  // between it and its containing block, a fixed one escapes them all).
  const clipCache = new Map();
  const clipsOver = (el) => {
    const cached = clipCache.get(el);
    if (cached !== undefined) return cached;
    const clips = [];
    let skipUntil = null;
    let node = el;
    for (let hops = 0; node !== null && node !== document.body && hops <= MAX_HOPS; hops += 1) {
      const current = node;
      node = node.parentElement;
      if (skipUntil !== null && current !== skipUntil) continue;
      skipUntil = null;
      const css = style(current);
      const paintContained = /\b(paint|strict|content)\b/u.test(css.contain);
      // Overflow does not apply to an inline box, nor to one that generates no box.
      const clipsBlockAxis = (css.overflowY !== "visible" || paintContained) &&
        !/^(inline|contents)$/u.test(css.display);
      // A scroll container that scrolls shows the rest of its text on scrolling, and a box around
      // it clips only what is scrolled out: neither is a cut.
      if (/(auto|scroll)/u.test(css.overflowY) && current.scrollHeight > current.clientHeight + 1) break;
      if (clipsBlockAxis && current.offsetHeight > 0) {
        const rect = current.getBoundingClientRect();
        const scale = rect.height / current.offsetHeight;
        const margin = css.overflowY === "clip" ? Number.parseFloat(css.overflowClipMargin) || 0 : 0;
        const top = rect.top + (current.clientTop - margin) * scale;
        const left = rect.left + current.clientLeft * scale;
        clips.push({
          host: current,
          top,
          bottom: top + (current.clientHeight + margin * 2) * scale,
          left,
          right: left + current.clientWidth * scale,
          // Text truncated with an ellipsis shows only what precedes it.
          ellipsis: css.textOverflow === "ellipsis" && current.scrollWidth > current.clientWidth + 0.5,
        });
      }
      if (css.position === "fixed") break;
      if (css.position === "absolute") {
        skipUntil = current.offsetParent;
        if (skipUntil === null) break;
      }
    }
    clipCache.set(el, clips);
    return clips;
  };

  const found = [];
  const range = document.createRange();
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node !== null; node = walker.nextNode()) {
    const text = node.textContent;
    if (text.trim() === "") continue;
    const parent = node.parentElement;
    if (!(parent instanceof HTMLElement)) continue;
    if (parent.closest("script, style, noscript, template, textarea, select, .hub-visually-hidden")) continue;
    if (!parent.checkVisibility({ opacityProperty: true, visibilityProperty: true, contentVisibilityAuto: true })) continue;
    const css = style(parent);
    if (css.writingMode.startsWith("vertical")) continue;
    const clips = clipsOver(parent);
    if (clips.length === 0) continue;
    const face = faceOf(css);
    const sizePx = Number.parseFloat(css.fontSize);
    const font = fontMetrics(face, sizePx);
    const contentArea = font.ascent + font.descent;
    if (!(contentArea > 0)) continue;
    const lang = parent.closest("[lang]")?.getAttribute("lang") || undefined;
    const graphemes = [...segmenter.segment(text)];

    // Fast path: the run's deepest ink on each of its lines against each clip.
    let up = 0;
    let down = 0;
    let wordStart = true;
    for (const { segment } of graphemes) {
      const blank = segment.trim() === "";
      if (!blank) {
        const ink = inkOf(face, transformed(segment, css, lang, wordStart));
        up = Math.max(up, ink.up * sizePx);
        down = Math.max(down, ink.down * sizePx);
      }
      wordStart = blank;
    }
    range.selectNodeContents(node);
    const lines = [...range.getClientRects()].filter((rect) => rect.width > 0.5 && rect.height > 0.5);
    const suspect = lines.some((rect) => {
      const scale = rect.height / contentArea;
      const baseline = rect.top + font.ascent * scale;
      return clips.some(
        (clip) =>
          rect.right > clip.left &&
          rect.left < clip.right &&
          baseline >= clip.top &&
          baseline <= clip.bottom &&
          (baseline + down * scale > clip.bottom + MIN_CUT || baseline - up * scale < clip.top - MIN_CUT),
      );
    });
    if (!suspect) continue;

    // Slow path: each glyph that shows, against each clip.
    let worst = null;
    const cutGlyphs = new Set();
    wordStart = true;
    for (const { segment, index } of graphemes) {
      const blank = segment.trim() === "";
      const glyph = blank ? segment : transformed(segment, css, lang, wordStart);
      wordStart = blank;
      if (blank) continue;
      range.setStart(node, index);
      range.setEnd(node, index + segment.length);
      const rect = range.getBoundingClientRect();
      if (rect.width < 0.1 || rect.height < 0.5) continue;
      const scale = rect.height / contentArea;
      const baseline = rect.top + font.ascent * scale;
      const ink = inkOf(face, glyph);
      for (const clip of clips) {
        const right = clip.ellipsis ? clip.right - font.ellipsis * scale : clip.right;
        if (rect.right <= clip.left + 0.5 || rect.left >= right - 0.5) continue;
        if (baseline < clip.top || baseline > clip.bottom) continue;
        const below = baseline + ink.down * sizePx * scale - clip.bottom;
        const above = clip.top - (baseline - ink.up * sizePx * scale);
        const by = Math.max(below, above);
        if (by <= MIN_CUT) continue;
        cutGlyphs.add(glyph);
        if (worst === null || by > worst.by) worst = { by, side: below >= above ? "bottom" : "top", clip };
      }
    }
    if (worst === null) continue;
    const host = worst.clip.host;
    const hostRect = host.getBoundingClientRect();
    const hostCss = style(host);
    found.push({
      kind: "ink-clip",
      category: worst.side === "bottom" ? "descender" : "ascender",
      component: component(parent),
      selector: host === parent ? selector(host) : `${selector(host)} ${selector(parent)}`,
      text: clean(text).slice(0, MAX_TEXT),
      size: `+${worst.by.toFixed(1)}px`,
      glyphs: [...cutGlyphs].slice(0, 8).join(" "),
      font: `${css.fontSize}/${css.lineHeight} ${css.fontFamily.split(",")[0].replace(/"/gu, "")}`,
      box: `${Math.round(hostRect.width)}x${Math.round(hostRect.height)} ` +
        `pad ${hostCss.paddingTop}/${hostCss.paddingBottom} ${hostCss.overflowX}/${hostCss.overflowY}`,
    });
  }
  return found;
}
