import postcss from "postcss";

// rgb(var(--pack-channels) / alpha) derives a token, rather than introducing a palette.
const colour = /#[0-9a-f]{3,8}\b|\brgba?\((?!\s*var\()|\bhsla?\(/i;
const milliseconds = /\b\d+(?:\.\d+)?ms\b/;
const keywords = /^(?:none|inherit|initial|unset|revert|revert-layer)$/;
function tokenValue(value) {
  let rest = value.trim();
  let seen = false;
  while (rest.startsWith("var(--")) {
    seen = true;
    let depth = 0, end = -1;
    for (let index = 3; index < rest.length; index += 1) {
      if (rest[index] === "(") depth += 1;
      if (rest[index] === ")" && --depth === 0) { end = index; break; }
    }
    if (end < 0) return false;
    rest = rest.slice(end + 1).trim();
    if (rest.startsWith(",")) rest = rest.slice(1).trim();
  }
  return seen && rest === "";
}

/** Definitions are not consumers. Restrict authored palette recipes to the contract's owners. */
function paletteDefinition(file, root, declaration) {
  if (!declaration.prop.startsWith("--")) return false;
  if (/^styles\/tokens\/(?:looks\/[^/]+|foundation|semantic|previews)\.css$/.test(file)) return true;
  const pack = file.match(/^styles\/skins\/shell-(sky|night|lens|horizon|pixel|relay)\.css$/)?.[1];
  if (!pack || !declaration.prop.startsWith(`--${pack}-`)) return false;
  const marked = root.nodes.some(node => node.type === "comment" && /PACK TOKENS/i.test(node.text));
  return marked && declaration.parent.type === "rule" && declaration.parent.parent === root &&
    declaration.parent.selectors.every(selector => new RegExp(`^\\.hub-look-${pack}-(?:light|dark)$`).test(selector));
}

/** The value with every var(...) group removed (balanced), so only literal parts remain. */
function withoutTokens(value) {
  let out = "", depth = 0;
  for (let index = 0; index < value.length; index += 1) {
    if (depth === 0 && value.startsWith("var(", index)) { depth = 1; index += 3; continue; }
    if (depth > 0) {
      if (value[index] === "(") depth += 1;
      if (value[index] === ")") depth -= 1;
      continue;
    }
    out += value[index];
  }
  return out.replace(/!important/g, "").trim();
}

const typographyProps = new Set(["font", "font-size", "font-weight", "line-height", "letter-spacing", "font-family"]);
const typeKeywords = /^(?:none|inherit|initial|unset|revert|revert-layer|normal)$/;

/**
 * Type comes from the scale (design-system 3.6): a size, weight, line height, tracking or family
 * written as a literal outside the token files bypasses it. A geometry-derived size (a calc() or
 * round() over a token, the Horizon beacon's) is derived, not a one-off; a 0 or 1 line height and
 * no tracking are layout, not type. @font-face descriptors declare a face, they style nothing.
 */
function rawTypography(prop, value, declaration) {
  if (!typographyProps.has(prop)) return false;
  if (declaration.parent?.type === "atrule" && declaration.parent.name === "font-face") return false;
  const rest = withoutTokens(value);
  if (rest === "" || typeKeywords.test(rest)) return false;
  if (/var\(/.test(value) && /\b(?:calc|round|clamp|min|max)\(/.test(value)) return false;
  if (prop === "line-height" && /^(?:0|1)$/.test(rest)) return false;
  if (prop === "letter-spacing" && rest === "0") return false;
  return /\d|["']|\b(?:sans-serif|serif|monospace|system-ui|ui-monospace)\b/.test(rest);
}

/** Parse declarations, rather than matching comments, selectors or pieces of token names. */
export function inspectStylesheet(file, css) {
  const root = postcss.parse(css, { from: file }), violations = [], uses = [], definitions = [];
  root.walkDecls(declaration => {
    const { prop, value } = declaration, line = declaration.source.start.line;
    const custom = prop.startsWith("--"), tokenFile = file.startsWith("styles/tokens/");
    const add = kind => violations.push({ file, line, kind, property: prop, value });
    if (custom && prop.startsWith("--hub-")) definitions.push(prop);
    for (const match of value.matchAll(/var\(\s*(--hub-[a-z0-9-]+)/gi)) uses.push({ file, line, token: match[1] });
    const palette = paletteDefinition(file, root, declaration);
    if (colour.test(value) && !palette) add("raw-color");
    if (/^border(?:-[a-z-]+)?-radius$/.test(prop) && /\d+(?:\.\d+)?px\b/.test(value)) add("raw-radius");
    if (milliseconds.test(value) && !(custom && tokenFile)) add("raw-motion-time");
    if (prop === "backdrop-filter" && file !== "styles/materials/surfaces.css" && !keywords.test(value) && !tokenValue(value)) add("local-glass-recipe");
    if (prop === "box-shadow" && !keywords.test(value) && !tokenValue(value)) add("raw-shadow");
    if (prop === "z-index" && /^-?\d+$/.test(value)) add("raw-z-index");
    if (!tokenFile && rawTypography(prop, value, declaration)) add("raw-typography");
  });
  return { violations, uses, definitions };
}
