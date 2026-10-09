// Browser-serializable normalizer shared by explicit capture and read-only validation.
export function normalizeReferenceFrame() {
  for (const animation of document.getAnimations()) {
    const iterations = animation.effect?.getTiming().iterations;
    if (iterations === Infinity) { animation.pause(); animation.currentTime = 0; }
    else { try { animation.finish(); } catch {} animation.pause(); }
  }
  if (!document.getElementById('hub-reference-static-frame')) {
    const style = document.createElement('style');
    style.id = 'hub-reference-static-frame';
    style.textContent = '*,*::before,*::after{animation:none!important;transition:none!important;caret-color:transparent!important}';
    document.head.append(style);
  }
}

// Browser-serializable static anatomy probe. Never records user text, clocks or world pixels.
export function probeReference({ state, look }) {
  const selector = (scope, part = 'root') => `[data-scope="${scope}"][data-part="${part}"]`;
  const specifications = [
    ['root', 'html', true], ['shell', 'main[data-scope="shell"]', true],
    ['nav', selector('shell', 'nav'), true], ['stage', selector('shell', 'stage'), true],
    ['header', selector('shell', 'stage-header'), true],
    ['channel', selector('space-channel'), state === 'chat'],
    ['composer', selector('composer'), state === 'chat'],
    ['composer-bar', selector('composer', 'bar'), state === 'chat'],
    ['voice', selector('voice-stage'), state === 'voice'],
    ['tiles', selector('voice-stage', 'tiles'), state === 'voice'],
    ['voice-title', selector('voice-stage', 'title'), false],
  ];
  const geometry = ['x', 'y', 'width', 'height'];
  const properties = ['fontFamily', 'fontSize', 'fontWeight', 'fontStyle', 'fontStretch',
    'textTransform', 'lineHeight',
    'letterSpacing', 'color', 'backgroundColor', 'borderTopWidth', 'borderRightWidth',
    'borderBottomWidth', 'borderLeftWidth', 'borderTopStyle', 'borderRightStyle',
    'borderBottomStyle', 'borderLeftStyle', 'borderTopColor', 'borderRightColor',
    'borderBottomColor', 'borderLeftColor', 'borderTopLeftRadius', 'borderTopRightRadius',
    'borderBottomLeftRadius', 'borderBottomRightRadius'];
  const nodes = {}, missing = [];
  function add(key, node) {
    const rect = node.getBoundingClientRect(), css = getComputedStyle(node);
    if (!rect.width || !rect.height || css.display === 'none' || css.visibility === 'hidden') return false;
    nodes[key] = { geometry: Object.fromEntries(geometry.map((name) => [name, rect[name]])),
      style: Object.fromEntries(properties.map((name) => [name, css[name]])) };
    return true;
  }
  for (const [key, query, required] of specifications) {
    const node = [...document.querySelectorAll(query)].find((candidate) => {
      const rect = candidate.getBoundingClientRect();
      return rect.width && rect.height && getComputedStyle(candidate).visibility !== 'hidden';
    });
    if (!node || !add(key, node)) { if (required) missing.push(key); }
  }
  if (state === 'voice') {
    const tiles = [...document.querySelectorAll(selector('voice-tile'))];
    tiles.forEach((node, index) => {
      const key = `tile-${index}`;
      if (add(key, node)) {
        // Speaking tint is volatile; compare the listening paint without changing the live frame.
        const speaking = node.getAttribute('data-speaking');
        try {
          if (speaking !== null) node.removeAttribute('data-speaking');
          nodes[key].style.backgroundColor = getComputedStyle(node).backgroundColor;
        } finally {
          if (speaking !== null) node.setAttribute('data-speaking', speaking);
        }
        // Lens hides listening status but shows speaking status; total height is volatile.
        delete nodes[key].geometry.height;
      }
      const avatar = node.querySelector(selector('voice-tile', 'avatar'));
      const name = node.querySelector(selector('voice-tile', 'name'));
      if (avatar) add(`${key}-avatar`, avatar);
      if (name) add(`${key}-name`, name);
    });
    if (!tiles.length) missing.push('voice tiles');
  }
  return { version: 1, state, look, viewport: { width: innerWidth, height: innerHeight }, nodes, missing };
}
