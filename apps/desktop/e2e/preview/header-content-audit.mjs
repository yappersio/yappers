/** Header containment, plain search, dock labels and the Horizon arc. */
export function collectHeaderContent() {
  const header = document.querySelector('header[data-region="banner"]');
  const issues = [], children = [], fit = [];
  if (!header) return { children, fit, issues: [{ kind: 'missing-header' }] };
  const shell = header.closest('[data-scope="shell"][data-part="root"]');
  const scale = shell.getBoundingClientRect().width / shell.clientWidth;
  const visible = n => !n.closest('[data-far]') &&
    n.checkVisibility({ opacityProperty: true, visibilityProperty: true }) && rect(n).width > .5;
  const rect = n => n.getBoundingClientRect().toJSON();
  const num = v => parseFloat(v) || 0;
  const chrome = css => num(css.paddingLeft) + num(css.paddingRight) +
    num(css.borderLeftWidth) + num(css.borderRightWidth);
  const selectors = ['[data-header-cluster]', '[data-header-middle]', '[data-region="sysnav"]',
    '[data-region="sysnav"] [data-part="list"]', '[data-region="sysnav"] [data-part="entry"]',
    '[data-region="sysnav"] button', '[data-region="sysnav"] a[href]',
    '[data-shell-part="search"]'];
  for (const parent of header.querySelectorAll(selectors.join(','))) {
    if (!visible(parent)) continue;
    const p = rect(parent);
    for (const child of parent.children) {
      if (!visible(child) || child.matches('[data-part="indicator"]')) continue;
      const css = getComputedStyle(child);
      // Vertical rails intentionally leave the titlebar; their own rows are checked.
      if (parent.matches('[data-header-middle]') && ['absolute', 'fixed'].includes(css.position)) {
        continue;
      }
      const c = rect(child);
      if (child.hasAttribute('data-type')) {
        c.top += Math.min(num(css.paddingTop), -Math.min(0, num(css.marginTop))) * scale;
        c.bottom -= Math.min(num(css.paddingBottom), -Math.min(0, num(css.marginBottom))) * scale;
      }
      const record = { parent: parent.dataset.scope || parent.className,
        child: child.dataset.scope || child.tagName, part: child.dataset.part, frame: p, box: c };
      children.push(record);
      if (c.left < p.left - .5 || c.right > p.right + .5 ||
        c.top < p.top - .5 || c.bottom > p.bottom + .5) {
        issues.push({ kind: 'header-child-outside-container', ...record });
      }
    }
  }
  const search = header.querySelector('[data-shell-part="search"]');
  if (search) {
    const css = getComputedStyle(search), centre = rect(search);
    const right = search.closest('[data-header-cluster="right"]');
    const captions = right?.querySelector('[data-scope="window-controls"] button');
    for (const pane of document.querySelectorAll(
      '[data-scope="world"][data-part="glass"]:not([data-pane]),' +
      '[data-part="glass"][data-pane="pills"]')) {
      if (!visible(pane)) continue;
      const css = getComputedStyle(pane), p = rect(pane);
      const path = css.clipPath.match(/^path\(["'](.*)["']\)$/);
      if (!path) continue;
      const context = document.createElement('canvas').getContext('2d');
      const localScale = pane.offsetWidth ? p.width / pane.offsetWidth : 1;
      if (context.isPointInPath(new Path2D(path[1]),
        ((centre.left + centre.right) / 2 - p.left) / localScale,
        ((centre.top + centre.bottom) / 2 - p.top) / localScale)) {
        issues.push({ kind: 'search-has-baked-plate', clip: css.clipPath });
      }
    }
    if (search.querySelector('[data-part="placeholder"],[data-part="kbd"],input')) {
      issues.push({ kind: 'search-field-content' });
    }
    const resting = !search.matches(':hover,:focus-visible');
    if (css.backgroundImage !== 'none' || css.boxShadow !== 'none' || num(css.borderTopWidth) ||
      resting && css.backgroundColor !== 'rgba(0, 0, 0, 0)') {
      issues.push({ kind: 'search-has-chrome' });
    }
    for (const pseudo of ['::before', '::after']) {
      const paint = getComputedStyle(search, pseudo);
      if (resting && paint.content !== 'none' && (paint.backgroundColor !== 'rgba(0, 0, 0, 0)' ||
        paint.boxShadow !== 'none' || num(paint.borderTopWidth))) {
        issues.push({ kind: 'search-pseudo-chrome', pseudo });
      }
    }
    if (num(css.marginRight)) issues.push({ kind: 'search-extra-margin' });
    if (captions) {
      const a = rect(search), b = rect(captions), small = num(getComputedStyle(right).columnGap);
      const frame = rect(captions.closest('[data-scope="window-controls"][data-part="root"]'));
      const gap = (frame.left - a.right) / scale;
      const offset = Math.abs((a.top + a.bottom - b.top - b.bottom) / 2 / scale);
      if (Math.abs(gap - small) > .5) issues.push({ kind: 'search-caption-gap', gap, small });
      if (offset > 1) issues.push({ kind: 'search-caption-centre', offset });
    }
  }
  const empty = '[data-presentation="empty"] [data-switcher-item]';
  for (const button of header.querySelectorAll(empty)) {
    const label = button.querySelector('[data-dock-action-name], [data-part="label"]');
    const glyph = button.querySelector('[data-part="thumb-frame"], svg');
    if (!label || !glyph || !visible(label)) continue;
    const text = rect(label), icon = rect(glyph), control = rect(button);
    if (Math.abs((text.top + text.bottom - icon.top - icon.bottom) / 2 / scale) > 2 ||
      text.left < icon.right - .5 || text.right > control.right + .5) {
      issues.push({ kind: 'empty-dock-not-inline', label: label.textContent, text, icon, control });
    }
  }
  const street = header.querySelector('[data-region="switcher"][data-density="names"]');
  if (street?.closest('[data-layout="pixel"]')) {
    for (const name of street.querySelectorAll('[data-scroller] [data-part="name"]')) {
      if (!visible(name)) continue;
      const range = document.createRange();
      range.selectNodeContents(name);
      const textWidth = range.getBoundingClientRect().width / scale;
      const width = rect(name).width / scale;
      if (textWidth > width + .01) {
        issues.push({ kind: 'pixel-name-truncated', name: name.textContent, width, textWidth });
      }
    }
  }
  const arcDock = header.closest('[data-layout="horizon"]') &&
    header.querySelector('[data-region="switcher"]');
  if (arcDock) {
    const arcEntries = [...arcDock.querySelectorAll('[data-arc]:not([data-far])')];
    const apex = arcEntries.sort((a, b) =>
      num(getComputedStyle(b).getPropertyValue('--act')) -
      num(getComputedStyle(a).getPropertyValue('--act')))[0];
    const target = apex?.querySelector('[data-switcher-item]') ??
      arcDock.querySelector('[data-part="list"]');
    const bounds = rect(target);
    const offset = Math.abs((bounds.left + bounds.right - innerWidth) / 2) / scale;
    fit.push({ kind: 'horizon-centre', offset, box: bounds });
    if (offset > 2) issues.push({ kind: 'horizon-centre', offset });
    for (const entry of arcEntries) {
      const box = rect(entry.querySelector('[data-switcher-item]'));
      const x = (box.left + box.right) / 2 / scale, y = (box.top + box.bottom) / 2 / scale;
      const curve = 3250 - Math.sqrt(3200 ** 2 - (x - innerWidth / scale / 2) ** 2);
      const compactLane = innerWidth / scale < 900 ? 56 : 0;
      if (Math.abs(y - curve - compactLane) > 2) {
        issues.push({ kind: 'horizon-off-arc', x, y, curve });
      }
    }
  }
  return { children, fit, issues };
}
