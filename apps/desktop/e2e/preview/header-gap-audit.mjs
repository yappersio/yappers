/** Page-side audit: the inter-cluster space is free; neighbours within a cluster are packed. */
export function collectHeaderGaps() {
  const header = document.querySelector('header[data-region="banner"]');
  if (!header) return { gaps: [], issues: [] };
  const shell = header.closest('[data-scope="shell"][data-part="root"]');
  const scale = shell.getBoundingClientRect().width / shell.clientWidth;
  const css = getComputedStyle(header);
  const token = parseFloat(css.getPropertyValue('--hub-header-gap')) || parseFloat(css.columnGap) || parseFloat(css.getPropertyValue('--hub-space-2')) || 8;
  const visible = node => !node.closest('[inert],[data-fit-hidden],[data-far]') &&
    node.checkVisibility({ opacityProperty: true, visibilityProperty: true }) && node.getBoundingClientRect().width > .5;
  const box = node => {
    const r = node.getBoundingClientRect();
    let left = r.left, right = r.right;
    const scroller = node.closest('[data-scroller]');
    if (scroller) { const clip = scroller.getBoundingClientRect(); left = Math.max(left, clip.left); right = Math.min(right, clip.right); }
    return { node, name: node.getAttribute('aria-label') || node.dataset.part || node.textContent.trim(), left, right, top: r.top, bottom: r.bottom };
  };
  const brand = header.querySelector('[data-scope="shell"][data-part="brand"]');
  const dock = header.querySelector('[data-region="switcher"]');
  const left = [brand, ...(dock?.querySelectorAll('[data-switcher-item], .shell-spaces-menu') ?? [])]
    .filter(Boolean).filter(visible).map(box).filter(r => r.right > r.left + .5);
  const right = [...header.querySelectorAll('[data-scope="search-pill"][data-part="root"],[data-region="sysnav"] a,[data-region="sysnav"] button,[data-scope="window-controls"] button,[data-scope="status-pill"][data-part="root"]:not([data-quiet]),[data-scope="voice-chip"][data-part="root"],[data-scope="dm-call-chip"][data-part="root"]')]
    .filter(visible).map(box);
  const gaps = [];
  const compare = (cluster, rows, vertical = false) => {
    rows.sort((a,b) => vertical ? a.top-b.top : a.left-b.left);
    for (let i=1;i<rows.length;i++) {
      const a=rows[i-1], b=rows[i];
      if (!vertical && Math.min(a.bottom,b.bottom)-Math.max(a.top,b.top) < 2) continue;
      const gap = (vertical ? b.top-a.bottom : b.left-a.right) / scale;
      gaps.push({ cluster, from:a.name, to:b.name, gap:Number(gap.toFixed(2)), token, limit:token+4 });
    }
  };
  const bottom = header.getBoundingClientRect().bottom;
  compare('left', left.filter(r => r.top < bottom));
  compare('right', right.filter(r => r.top < bottom));
  // The rail is a vertical cluster; horizontal orbit slots use the header's packed row.
  if (dock && getComputedStyle(dock).flexDirection === 'column')
    compare('rail-actions', left.filter(r => r.node.matches('[data-switcher-item="create"],[data-switcher-item="join"]')), true);
  const orbitActions = left.filter(r => r.node.closest('[data-arc-action]'));
  if (orbitActions.some(r => r.top >= bottom)) compare('orbit-actions', orbitActions);
  return { gaps, issues:gaps.filter(g => g.gap > g.limit).map(g => ({kind:'header-gap', ...g})) };
}
