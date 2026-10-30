/** Badge containment, glyph overlap and Relay's shared cut corners. */
export function collectHeaderBadges() {
  const header = document.querySelector('header[data-region="banner"]');
  if (!header) return { badges: [], issues: [] };
  const shell = header.closest('[data-scope="shell"][data-part="root"]');
  const scale = shell.getBoundingClientRect().width / shell.clientWidth;
  const visible = node => !node.closest('[inert],[data-fit-hidden],[data-far]') &&
    node.checkVisibility({ opacityProperty: true, visibilityProperty: true });
  const rect = node => node.getBoundingClientRect().toJSON();
  const controls = [...header.querySelectorAll('button,a[href]')].filter(visible);
  const candidates = [...header.querySelectorAll([
    '[data-scope="badge"][data-part="root"]', '[data-scope="switcher"][data-part="badge"]',
    '[data-scope="switcher"][data-part="dot"]', '[data-scope="switcher"][data-part="count"]',
    '[data-scope="horizon-beacon"][data-part="badge"]',
    '[data-scope="relay-door"][data-part="badge"]',
  ].join(','))].filter(visible)
    // A positioning wrapper and its nested primitive paint one badge, not two.
    .filter(node => !node.querySelector('[data-scope="badge"][data-part="root"]'))
    .map(node => ({ node, pseudo: false }));
  for (const node of header.querySelectorAll('[data-switcher-item][data-join-requests]')) {
    const css = getComputedStyle(node, '::before');
    if (visible(node) && css.content !== 'none' &&
      parseFloat(css.width) <= 12 && parseFloat(css.height) <= 12) {
      candidates.push({ node, pseudo: true });
    }
  }
  const badges = [], issues = [], lengths = new Map();
  const length = value => {
    if (!value) return 0;
    if (!lengths.has(value)) {
      const probe = document.createElement('span');
      probe.style.cssText = 'position:fixed;visibility:hidden;height:0;padding:0;border:0';
      probe.style.width = value;
      document.body.append(probe);
      lengths.set(value, probe.getBoundingClientRect().width);
      probe.remove();
    }
    return lengths.get(value);
  };
  const overlap = (a, b) => Math.max(0, Math.min(a.right, b.right) - Math.max(a.left, b.left)) *
    Math.max(0, Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top));
  for (const { node: badge, pseudo } of candidates) {
    let b = rect(badge);
    if (pseudo) {
      const css = getComputedStyle(badge, '::before');
      const width = parseFloat(css.width) * scale, height = parseFloat(css.height) * scale;
      const left = css.left === 'auto' ? b.right - (parseFloat(css.right) || 0) * scale - width
        : b.left + (parseFloat(css.left) || 0) * scale;
      const top = css.top === 'auto' ? b.bottom - (parseFloat(css.bottom) || 0) * scale - height
        : b.top + (parseFloat(css.top) || 0) * scale;
      b = { left, right: left + width, top, bottom: top + height, width, height };
    }
    if (b.width < .5 || b.height < .5) continue;
    const control = badge.closest('button,a[href]');
    if (!control) { issues.push({ kind: 'badge-without-control' }); continue; }
    const c = rect(control);
    const name = control.getAttribute('aria-label') || control.textContent.trim();
    const scroller = badge.closest('[data-scroller]');
    if (scroller && !overlap(b, rect(scroller))) continue;
    const clip = scroller ? rect(scroller) : b;
    const paint = { left: Math.max(b.left, clip.left), right: Math.min(b.right, clip.right),
      top: Math.max(b.top, clip.top), bottom: Math.min(b.bottom, clip.bottom) };
    const record = { paint, control: name, scope: pseudo ? 'join-requests' : badge.dataset.scope,
      text: pseudo ? '' : badge.textContent.trim(), badge: b, frame: c };
    badges.push(record);
    const glyph = control.querySelector('[data-part="icon"] svg') || control.querySelector(
      '[data-part="thumb-frame"], [data-scope="horizon-beacon"][data-part="lens"]');
    if (glyph && !pseudo && /\d/.test(record.text)) {
      const g = rect(glyph);
      record.glyph = g;
      record.glyphOverlap = overlap(b, g) / (g.width * g.height);
      if (record.glyphOverlap > .301) issues.push({ kind: 'badge-covers-glyph', ...record });
      const label = control.querySelector('[data-scope="sysnav"][data-part="label"]');
      const labelled = label && visible(label) && rect(label).width > 0;
      if (!labelled && control.closest('[data-region="sysnav"]') && /^\d{2}/.test(record.text)) {
        issues.push({ kind: 'icon-badge-not-capped', ...record });
      }
    }
    const label = pseudo ? null : badge.querySelector('[data-scope="badge"][data-part="label"]');
    if (label) {
      const l = rect(label), css = getComputedStyle(label);
      if (label.scrollWidth > label.clientWidth + .5) {
        issues.push({ kind: 'badge-text-truncated', ...record });
      }
      // Typography's transparent ink padding has matching negative margins.
      const top = l.top + (parseFloat(css.paddingTop) || 0) * scale;
      const bottom = l.bottom - (parseFloat(css.paddingBottom) || 0) * scale;
      if (l.left < b.left - .5 || l.right > b.right + .5 ||
        top < b.top - .5 || bottom > b.bottom + .5) {
        issues.push({ kind: 'badge-text-outside-chip', ...record });
      }
    }
    const inset = { left: (b.left - c.left) / scale, right: (c.right - b.right) / scale,
      top: (b.top - c.top) / scale, bottom: (c.bottom - b.bottom) / scale };
    if (Object.values(inset).some(v => v < -.5)) {
      issues.push({ kind: 'badge-outside-frame', ...record });
    }
    for (const neighbour of controls) {
      if (neighbour === control || control.contains(neighbour) ||
        neighbour.contains(control)) continue;
      // A neighbour scrolled out of its row is clipped there and paints nothing here.
      const n = rect(neighbour), clip = neighbour.closest('[data-scroller]');
      const shown = clip ? { left: Math.max(n.left, rect(clip).left),
        right: Math.min(n.right, rect(clip).right), top: n.top, bottom: n.bottom } : n;
      if (overlap(paint, shown) > .25) {
        issues.push({ kind: 'badge-overlaps-neighbour', control: name,
          neighbour: neighbour.getAttribute('aria-label'), text: record.text });
      }
    }
    if (document.documentElement.classList.contains('hub-exp-relay')) {
      const styles = [getComputedStyle(control), getComputedStyle(control, '::before'),
        getComputedStyle(control, '::after')];
      for (const [corner, a, d] of [['tl', 'top', 'left'], ['tr', 'top', 'right'],
        ['bl', 'bottom', 'left'], ['br', 'bottom', 'right']]) {
        const cut = Math.max(...styles.map(css => length(
          css.getPropertyValue(`--hub-cut-${corner}`).trim())));
        if (cut > 0 && inset[a] + inset[d] < cut + .5) {
          issues.push({ kind: 'badge-crosses-cut', control: name, corner, cut, inset });
        }
      }
    }
  }
  for (let i = 0; i < badges.length; i++) for (const b of badges.slice(i + 1)) {
    const a = badges[i];
    if (a.control === b.control && a.frame.left === b.frame.left && a.frame.top === b.frame.top &&
      overlap(a.paint, b.paint) > .25) {
      issues.push({ kind: 'badge-overlaps-badge', control: a.control, a: a.scope, b: b.scope });
    }
  }
  return { badges, issues };
}
