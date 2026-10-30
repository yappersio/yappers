/** Page-side checks for the packed header edges and its flexible middle. */
export function collectHeaderGaps() {
  const header = document.querySelector('header[data-region="banner"]');
  if (!header) return { gaps: [], issues: [{ kind: 'missing-header' }] };
  const shell = header.closest('[data-scope="shell"][data-part="root"]');
  const scale = shell.getBoundingClientRect().width / shell.clientWidth;
  const css = getComputedStyle(header);
  const token = parseFloat(css.getPropertyValue('--hub-header-gap')) || 8;
  const visible = node => node && !node.closest('[inert],[data-fit-hidden],[data-far]') &&
    node.checkVisibility({ opacityProperty: true, visibilityProperty: true }) &&
    node.getBoundingClientRect().width > .5;
  const box = node => ({ ...node.getBoundingClientRect().toJSON(),
    name: node.getAttribute('aria-label') || node.dataset.part || node.textContent.trim() });
  const brand = header.querySelector('[data-header-cluster="left"]');
  const middle = header.querySelector('[data-header-middle]');
  const right = header.querySelector('[data-header-cluster="right"]');
  const search = header.querySelector('[data-shell-part="search"]');
  const issues = [], gaps = [];
  if (!brand || !middle || !right || !search) {
    return { gaps, issues: [{ kind: 'missing-header-region' }] };
  }
  const gap = (cluster, a, b, limit = token + 4) => {
    const value = Number(((b.left - a.right) / scale).toFixed(2));
    gaps.push({ cluster, from: a.name, to: b.name, gap: value, token, limit });
    return value;
  };
  const adjacent = (cluster, nodes, limit) => {
    const row = nodes.filter(visible).map(box).sort((a, b) => a.left - b.left);
    for (let i = 1; i < row.length; i++) gap(cluster, row[i - 1], row[i], limit);
  };
  const b = box(brand), m = box(middle), r = box(right), s = box(search), h = box(header);
  const follows = (a, b) => a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING;
  if (!follows(brand, middle) || !follows(middle, right)) issues.push({ kind: 'header-dom-order' });
  if (header.querySelector('[data-header-space]')) {
    issues.push({ kind: 'detached-flexible-spacer' });
  }
  adjacent('left-edge', [...brand.querySelectorAll(
    '[data-shell-part="drawer-toggle"],[data-scope="shell"][data-part="wordmark"]')]);
  const controls = [...right.querySelectorAll('[data-scope="window-controls"] button')];
  adjacent('right-edge', [search, ...controls]);
  const start = gap('middle-start', b, m), end = gap('middle-end', m, s);
  if (Math.abs(start - token) > 4 || Math.abs(end - token) > 4) {
    issues.push({ kind: 'middle-boundary-gap', start, end, token });
  }
  const arc = !!middle.closest('[data-layout="horizon"]');
  const children = [...middle.querySelectorAll(
    'a[href],button,[role="button"],[data-scope="voice-chip"][data-part="root"]')].filter(visible)
    .map(node => ({ node, ...box(node) })).filter(c => c.top < h.bottom && c.bottom > h.top);
  const first = children.filter(c => {
    const clip = c.node.closest('[data-scroller]')?.getBoundingClientRect();
    return !clip || c.right > clip.left && c.left < clip.right;
  }).sort((a, b) => a.left - b.left)[0];
  if (first && !arc) {
    const divider = middle.querySelector('[data-scope="sky-bar"], [data-scope="night-route"]');
    const edge = visible(divider) ? box(divider) : first;
    const group = first.node.closest('[data-header-nav]');
    // Computed margins are already CSS pixels, like the gaps measured above.
    const free = group ? parseFloat(getComputedStyle(group).marginInlineStart) || 0 : 0;
    if (gap('logo-to-content', b, edge, token + free + 4) < -.5) {
      issues.push({ kind: 'middle-before-logo' });
    }
  }
  const nav = middle.querySelector('[data-region="sysnav"][data-fit-axis="horizontal"]');
  const dock = middle.querySelector('[data-region="switcher"]');
  if (nav && box(nav).right > s.left + .5) issues.push({ kind: 'search-before-nav' });
  if (nav && dock && getComputedStyle(dock).position !== 'absolute' && !follows(dock, nav)) {
    issues.push({ kind: 'dock-nav-order' });
  }
  // Only the dock's trailing room may grow; its actions and navigation stay packed.
  for (const group of middle.querySelectorAll(
    '[data-part="actions"], [data-region="sysnav"] [data-part="list"]')) {
    const row = [...group.children].filter(n => getComputedStyle(n).position !== 'absolute');
    adjacent('middle-' + group.dataset.part, row,
      (parseFloat(getComputedStyle(group).columnGap) || 0) + 4);
  }
  adjacent('middle-items', [...middle.children].filter(n =>
    !['absolute', 'fixed'].includes(getComputedStyle(n).position)));
  if (dock && !arc) {
    const scroller = dock.querySelector('[data-scroller]');
    const actions = dock.querySelector('[data-part="actions"]');
    if (visible(scroller) && visible(actions) && scroller.scrollWidth <= scroller.clientWidth + 1) {
      const edge = [...scroller.children].filter(visible).map(box)
        .filter(item => item.right <= box(scroller).right + .5)
        .sort((a, b) => b.right - a.right)[0];
      if (edge) gap('middle-dock-actions', edge, box(actions));
    }
  }
  const firstCaption = controls.find(visible);
  if (firstCaption && box(firstCaption).left < s.right - .5) {
    issues.push({ kind: 'search-window-order' });
  }
  const paddingRight = parseFloat(css.paddingRight) || 0;
  if (Math.abs((h.right - r.right) / scale - paddingRight) > 1) {
    issues.push({ kind: 'right-edge-detached' });
  }
  if (s.width / scale > 44) issues.push({ kind: 'search-not-icon', width: s.width / scale });
  const expected = header.clientWidth - (parseFloat(css.paddingLeft) || 0) - paddingRight -
    b.width / scale - r.width / scale - 2 * token;
  if (Math.abs(m.width / scale - expected) > 4) {
    issues.push({ kind: 'middle-not-flexible', width: m.width / scale, expected });
  }
  const overflow = middle.querySelector('[data-destination="overflow"] button');
  const more = document.documentElement.lang.startsWith('tr') ? 'Di\u011fer' : 'More';
  if (visible(overflow) && !overflow.getAttribute('aria-label')?.startsWith(more)) {
    issues.push({ kind: 'overflow-name', expected: more,
      actual: overflow.getAttribute('aria-label') });
  }
  // Zoomed layouts land on fractional pixels; a hundredth over the limit is rounding.
  issues.push(...gaps.filter(g => g.gap > g.limit + .05).map(g => ({ kind: 'header-gap', ...g })));
  return { gaps, issues, regions: { brand: b, middle: m, right: r, search: s } };
}
