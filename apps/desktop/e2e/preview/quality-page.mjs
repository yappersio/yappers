// Serialized into the real preview page. Measurements are current-product invariants.
export function probeQuality({ state, look }) {
  const root = document.querySelector('#root');
  const main = document.querySelector('main[data-scope="shell"]');
  const clipped = (node) => {
    let rect = node.getBoundingClientRect();
    let area = { left: Math.max(0, rect.left), top: Math.max(0, rect.top),
      right: Math.min(innerWidth, rect.right), bottom: Math.min(innerHeight, rect.bottom) };
    for (let parent = node.parentElement; parent; parent = parent.parentElement) {
      const style = getComputedStyle(parent), box = parent.getBoundingClientRect();
      if (style.display === 'none' || style.visibility === 'hidden' || Number(style.opacity) < 0.05 ||
        parent.hidden || parent.inert) return null;
      if (/(hidden|clip|auto|scroll)/.test(style.overflowX)) {
        area.left = Math.max(area.left, box.left); area.right = Math.min(area.right, box.right);
      }
      if (/(hidden|clip|auto|scroll)/.test(style.overflowY)) {
        area.top = Math.max(area.top, box.top); area.bottom = Math.min(area.bottom, box.bottom);
      }
    }
    const style = getComputedStyle(node);
    return style.visibility !== 'hidden' && Number(style.opacity) >= 0.05 &&
      area.right - area.left > 4 && area.bottom - area.top > 4 ? area : null;
  };
  const target = (node) => `${node.dataset.scope ?? node.tagName.toLowerCase()}/${node.dataset.part ?? ''}:` +
    (node.getAttribute('aria-label') ?? node.textContent ?? '').trim().replace(/\s+/g, ' ').slice(0, 90);
  const canvas = document.createElement('canvas'); canvas.width = canvas.height = 1;
  const context = canvas.getContext('2d', { willReadFrequently: true });
  const colors = new Map();
  const rgba = (value) => {
    if (colors.has(value)) return colors.get(value);
    context.clearRect(0, 0, 1, 1); context.fillStyle = value; context.fillRect(0, 0, 1, 1);
    const pixels = [...context.getImageData(0, 0, 1, 1).data];
    pixels[3] /= 255; colors.set(value, pixels); return pixels;
  };
  const blend = (top, bottom) => {
    const alpha = top[3] + bottom[3] * (1 - top[3]);
    return alpha === 0 ? [0, 0, 0, 0] : [0, 1, 2].map((index) =>
      (top[index] * top[3] + bottom[index] * bottom[3] * (1 - top[3])) / alpha).concat(alpha);
  };
  const paintNodes = [...document.querySelectorAll('[data-scope="horizon-world"][data-part="pane"]')];
  const backing = (node) => {
    // A Space's cover is a sibling layer painted under the header text, so the ancestor walk below
    // would stop at the nav surface and miss it. The name and meta sit on the cover's ::after
    // scrim; read the scrim's real gradient stops at the text's four corners and model the
    // worst-case (lightest for light text, darkest for dark text) cover art behind them. This
    // replaces the old fixed 58% assumption and checks both axes.
    const header = node.closest('[data-scope="space-nav"][data-part="header"]');
    const cover = header
      ? [...header.children].find((child) => child.matches('[data-scope="space-nav"][data-part="cover"]'))
      : null;
    if (cover) {
      const coverBox = cover.getBoundingClientRect(), nodeBox = node.getBoundingClientRect();
      const scrim = getComputedStyle(cover, '::after');
      if (nodeBox.top >= coverBox.top && nodeBox.bottom <= coverBox.bottom &&
        nodeBox.left >= coverBox.left && nodeBox.right <= coverBox.right &&
        scrim.content !== 'none' && scrim.backgroundImage !== 'none') {
        const image = scrim.backgroundImage;
        const radialAt = image.indexOf('radial-gradient');
        const linearText = radialAt < 0 ? image : image.slice(0, radialAt);
        const radialText = radialAt < 0 ? '' : image.slice(radialAt);
        const stopsOf = (text) => {
          const stops = [];
          const pattern = /rgba?\(\s*0\s*,\s*0\s*,\s*0\s*(?:,\s*([\d.]+)\s*)?\)\s*([\d.]+)%/gu;
          for (const match of text.matchAll(pattern)) {
            stops.push({ alpha: match[1] === undefined ? 1 : Number(match[1]), at: Number(match[2]) / 100 });
          }
          return stops.sort((a, b) => a.at - b.at);
        };
        const alphaAt = (stops, at) => {
          if (stops.length === 0) return 0;
          if (at <= stops[0].at) return stops[0].alpha;
          for (let index = 1; index < stops.length; index += 1) {
            const next = stops[index], previous = stops[index - 1];
            if (at <= next.at) {
              const span = next.at - previous.at;
              return span === 0 ? next.alpha : previous.alpha + (next.alpha - previous.alpha) * (at - previous.at) / span;
            }
          }
          return stops[stops.length - 1].alpha;
        };
        const linear = stopsOf(linearText), radial = stopsOf(radialText);
        const width = coverBox.width || 1, height = coverBox.height || 1;
        const corners = [
          [nodeBox.left, nodeBox.top], [nodeBox.right, nodeBox.top],
          [nodeBox.left, nodeBox.bottom], [nodeBox.right, nodeBox.bottom],
        ];
        let least = 1;
        for (const [x, y] of corners) {
          // `linear-gradient(to top)` stops count from the bottom; the radial starts at the
          // cover's top-right and its default ellipse reaches the opposite corner.
          const linearAlpha = alphaAt(linear, 1 - (y - coverBox.top) / height);
          const distance = Math.hypot((coverBox.right - x) / width, (y - coverBox.top) / height);
          const radialAlpha = alphaAt(radial, distance);
          const alpha = 1 - (1 - linearAlpha) * (1 - radialAlpha);
          least = Math.min(least, alpha);
        }
        const text = rgba(getComputedStyle(node).color);
        const lightText = 0.2126 * text[0] + 0.7152 * text[1] + 0.0722 * text[2] > 140;
        const base = lightText ? 255 : 0;
        const gray = Math.round(base * (1 - least));
        return { alpha: 1, color: [gray, gray, gray] };
      }
    }
    let color = [0, 0, 0, 0], image = false;
    for (let parent = node; parent && parent !== root; parent = parent.parentElement) {
      if (parent.dataset.scope === 'world' ||
        (parent.dataset.scope === 'shell' && parent.dataset.part === 'root')) break;
      const style = getComputedStyle(parent);
      // Buttons paint their stepped/chamfered surface on ::before, below the label.
      if (parent.matches('[data-scope="button"][data-part="root"], ' +
        '[data-scope="icon-button"][data-part="root"]')) {
        const surface = getComputedStyle(parent, '::before');
        if (surface.content !== 'none' && Number(surface.opacity) > 0) {
          image ||= surface.backgroundImage !== 'none';
          const fill = rgba(surface.backgroundColor).slice();
          fill[3] *= Number(surface.opacity);
          color = blend(color, fill);
        }
      }
      image ||= style.backgroundImage !== 'none';
      color = blend(color, rgba(style.backgroundColor));
      // A layout's own solid/tinted fill is a real backing; its world sibling is behind it.
      // Do not traverse farther into the shell root's base colour behind the actual artwork.
      if (parent.dataset.part === 'layout') break;
      if (color[3] > 0.98) break;
    }
    if (color[3] < 0.8 && main) {
      const box = node.getBoundingClientRect(), x = (box.left + box.right) / 2, y = (box.top + box.bottom) / 2;
      const pane = paintNodes.find((candidate) => {
        const area = clipped(candidate), rect = candidate.getBoundingClientRect();
        return area && x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom;
      });
      if (pane) color = blend(color, rgba(getComputedStyle(pane).backgroundColor));
    }
    const base = look.endsWith('-light') ? [255, 255, 255, 1] : [12, 20, 30, 1];
    return { alpha: color[3], color: image || color[3] < 0.8 ? null : blend(color, base).slice(0, 3) };
  };
  const required = {
    chat: '[data-scope="space-channel"][data-part="root"]',
    // Joined, the voice channel shows its call: the surface, then the call's chat.
    voice: '.call-surface',
    messages: '[data-scope="messages-conversation"][data-part="root"]',
    home: '[data-scope="home-hero"][data-part="root"]',
    settings: '[data-scope="settings-page"][data-part="root"]',
    empty: '[data-scope="space-edge"][data-part="root"]',
  };
  const missing = [];
  if (!root?.firstElementChild) missing.push('app root');
  if (required[state] && ![...document.querySelectorAll(required[state])].some(clipped)) missing.push(state);
  const controls = [];
  for (const node of document.querySelectorAll('button,input,textarea,[role="combobox"]')) {
    if (node.disabled || node.getAttribute('aria-disabled') === 'true') continue;
    // Horizon's distant arc beacons are passive pointer hints; keys bring them into reach.
    const farBeacon = node.closest(
      '.hub-exp-horizon .hub-scope-switcher.hub-part-entry[data-arc][data-far]',
    );
    if (farBeacon && getComputedStyle(node).pointerEvents === 'none') continue;
    const area = clipped(node); if (!area) continue;
    const box = node.getBoundingClientRect();
    // Scrollable rails intentionally reveal partial edge items; require the visible center to work.
    const x = (area.left + area.right) / 2, y = (area.top + area.bottom) / 2;
    const hit = document.elementFromPoint(x, y);
    const outside = box.width > innerWidth + 1 || box.height > innerHeight + 1;
    // A card-wide open target can sit over an inline picture's own open button when the timeline
    // clips the picture to its band; both press the same viewer. That is not a covered control.
    const sameOpen = hit !== null && !node.contains(hit) && hit !== node &&
      node.matches('[data-scope="inline-attachment"][data-part="image-open"]') &&
      hit.closest('[data-scope="space-attachment"][data-part="open"]') !== null &&
      hit.getAttribute('aria-label') === node.getAttribute('aria-label');
    controls.push({ target: target(node), outside,
      covered: hit && !node.contains(hit) && hit !== node && !sameOpen ? target(hit) : null });
  }
  const text = [];
  const nodes = document.querySelectorAll('[data-type]');
  for (const node of nodes) {
    if (!clipped(node) || !node.textContent.trim() || node.children.length > 2 ||
      node.closest('[aria-disabled="true"],button:disabled,[aria-hidden="true"]')) continue;
    const style = getComputedStyle(node), color = rgba(style.color);
    if (color[3] < 0.99) continue; // Disabled/decorative fades are separate from active text.
    const type = node.dataset.type;
    const backed = backing(node);
    const requiresBacking = node.closest('[data-scope="space-edge"], [data-scope="settings-page"], ' +
      '[data-scope="messages-conversation"], [data-scope="viewer-text"], [data-scope="viewer-code"]') !== null ||
      (look.startsWith('sky-') && node.closest('[data-scope="home-hero"][data-part="content"]') !== null);
    const fontSize = parseFloat(style.fontSize);
    text.push({ target: target(node), color, background: backed.color, backingAlpha: backed.alpha,
      requiresBacking, fontSize, minimumFont: /^(badge|code|mono|section-label)$/.test(type) ? 9 :
        /^(caption|meta|nav-item|label|micro)$/.test(type) ? 10 : 11,
      large: fontSize >= 24 || (fontSize >= 18.66 && Number(style.fontWeight) >= 700) });
  }
  const paint = [];
  const visible = (selector) => [...document.querySelectorAll(selector)].find(clipped);
  if (state === 'voice' && look.startsWith('sky-')) {
    const header = visible('[data-scope="shell"][data-part="stage"] > [data-part="stage-header"]');
    paint.push({ target: 'Sky floating voice header', valid: header && rgba(getComputedStyle(header).backgroundColor)[3] === 0,
      detail: 'A rectangular fill behind the two rounded capsules' });
  }
  if (state === 'chat' && look.startsWith('lens-')) {
    const channel = visible(required.chat);
    paint.push({ target: 'Aperture physical sheet', valid: channel && rgba(getComputedStyle(channel).backgroundColor)[3] === 0,
      detail: 'Channel paints twice over its surrounding sheet' });
  }
  if (state === 'chat' && look === 'horizon-dark' && !matchMedia('(forced-colors: active)').matches) {
    const channel = visible(required.chat);
    paint.push({ target: 'Horizon world plate', valid: channel && rgba(getComputedStyle(channel).backgroundColor)[3] === 0,
      detail: 'Foreground paints twice over the world plate' });
  }
  const corners = [];
  for (const node of document.querySelectorAll('[data-scope="dialog"][data-part="content"], [data-scope="lens-sheet"]')) {
    if (!clipped(node)) continue;
    const style = getComputedStyle(node), box = node.getBoundingClientRect();
    if (parseFloat(style.borderTopLeftRadius) < 4 || /hidden|clip/.test(style.overflow)) continue;
    for (const child of node.children) {
      const inner = child.getBoundingClientRect(), css = getComputedStyle(child);
      if (rgba(css.backgroundColor)[3] > 0.8 && parseFloat(css.borderTopLeftRadius) === 0 &&
        Math.abs(inner.left - box.left) < 1 && Math.abs(inner.top - box.top) < 1 &&
        inner.width > box.width - 2) {
        corners.push({ target: target(child), detail: 'Square child fill reaches outside rounded parent without clipping' });
      }
    }
  }
  const tiles = [...document.querySelectorAll('[data-scope="voice-tile"][data-part="root"]')];
  const voiceRows = [];
  for (const tile of tiles.filter(clipped)) {
    const top = tile.getBoundingClientRect().top;
    const row = voiceRows.find((item) => Math.abs(item.top - top) < 2);
    if (row) row.count += 1;
    else voiceRows.push({ top, count: 1 });
  }
  return { missing, viewportOverflow: document.documentElement.scrollWidth - innerWidth,
    stageColumns: main ? getComputedStyle(main).gridTemplateColumns.split(' ').map(parseFloat) : [1],
    controls, text, paint, corners, shifts: [],
    voiceRows: tiles.length === 4 ? voiceRows.map((row) => row.count) : [] };
}
