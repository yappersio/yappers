// Runs in the preview page. Check painted structures, not only the outer shell rectangle.
export function thresholdGeometry() {
  const issues = [];
  const query = selector => [...document.querySelectorAll(selector)];
  const visible = node => !node.closest('[inert]') && node.checkVisibility({
    opacityProperty: true, visibilityProperty: true,
  }) && node.getBoundingClientRect().top < innerHeight && node.getBoundingClientRect().bottom > 0;
  const box = node => node.getBoundingClientRect();
  const contains = (a, b) => b.left >= a.left - 1 && b.right <= a.right + 1 &&
    b.top >= a.top - 1 && b.bottom <= a.bottom + 1;
  const overlaps = (a, b) => Math.min(a.right, b.right) - Math.max(a.left, b.left) > 1 &&
    Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > 1;
  for (const row of query('.hub-scope-channel-row.hub-part-link,' +
    '.hub-scope-voice-channel.hub-part-row')) {
    if (!visible(row)) continue;
    const bounds = box(row);
    for (const part of row.children) {
      if (!visible(part)) continue;
      const b = box(part);
      if (!contains(bounds, b)) issues.push('escaped channel part');
      if (b.height && Math.abs((b.top + b.bottom - bounds.top - bounds.bottom) / 2) > 1)
        issues.push('channel centre line');
    }
  }
  for (const row of query('.hub-scope-space-members.hub-part-row')) {
    if (!visible(row)) continue;
    const bounds = box(row);
    if (row.hasAttribute('data-has-role-chips') && bounds.height > 61)
      issues.push('member empty band');
    const name = row.querySelector('.hub-part-name'), chips = row.querySelector('.hub-part-role-chips');
    const tools = row.querySelector('.hub-part-tools');
    for (const part of row.children) {
      if (visible(part) && !contains(bounds, box(part))) issues.push('escaped member part');
    }
    if (chips && visible(chips)) {
      if (Math.abs(box(chips).bottom - box(name).bottom) > 4) issues.push('role baseline');
      if (tools && overlaps(box(chips), box(tools))) issues.push('tools cover roles');
    }
  }
  const foot = document.querySelector(
    '.hub-scope-voice-stage.hub-part-foot,.call-stage-handle');
  const scroll = document.querySelector('.hub-scope-voice-stage.hub-part-scroll,.call-surface');
  if (foot && scroll?.matches('.call-surface') && box(scroll).bottom > box(foot).top + 1)
    issues.push('tile under controls');
  if (foot && scroll && !scroll.matches('.call-surface'))
  for (const tile of query('.hub-scope-voice-tile.hub-part-root')) {
    if (!visible(tile) || !scroll.contains(tile)) continue;
    if (overlaps(box(tile), box(foot))) issues.push('tile under controls');
    if (!contains(box(scroll), box(tile))) issues.push('tile outside scroll viewport');
  }
  for (const controls of query('.hub-scope-voice-panel.hub-part-controls')) {
    if (!visible(controls)) continue;
    const buttons = [...controls.children].filter(visible);
    if (new Set(buttons.map(node => Math.round(box(node).top))).size > 1)
      issues.push('voice footer wrapped');
    if (buttons.some(node => !contains(box(controls), box(node)))) issues.push('voice footer escape');
  }
  const title = document.querySelector('.hub-scope-voice-panel.hub-part-state');
  if (title && title.scrollWidth > title.clientWidth &&
    getComputedStyle(title).textOverflow !== 'ellipsis') issues.push('hard-clipped voice title');
  const sheet = document.querySelector('#hub-shell-context-overlay');
  if (sheet && visible(sheet) && parseFloat(getComputedStyle(sheet).borderInlineStartWidth) < 1)
    issues.push('missing context edge');
  const dock = document.querySelector('.mobile-dock');
  if (dock && visible(dock)) {
    const actions = [...dock.children].filter(node => node.matches('button'));
    const list = dock.querySelector('.hub-scope-switcher.hub-part-root');
    if (list) for (const action of actions) {
      if (overlaps(box(action), box(list))) issues.push('phone rail overlaps action');
    }
  }
  // At the product-shot size the full call roster must fit above the voice footer.
  if (innerWidth === 1440) {
    const panel = document.querySelector('.hub-scope-voice-panel.hub-part-root');
    for (const row of query('.hub-scope-voice-participant.hub-part-root')) {
      if (panel && box(row).bottom > box(panel).top + 1) issues.push('participant behind footer');
    }
  }
  const stage = document.querySelector('[data-scope="shell"][data-region="stage"]');
  const shell = document.querySelector('.hub-scope-shell.hub-part-root');
  if (shell?.dataset.context === 'docked' && box(stage).width < 639)
    issues.push('stage below dock floor');
  if (document.documentElement.scrollWidth > innerWidth) issues.push('page overflow');
  return { issues: [...new Set(issues)], context: shell?.dataset.context,
    stage: stage && box(stage).toJSON(), language: document.documentElement.lang };
}

// One reversible mutation per predicate. Run on the state where that structure exists.
export async function injectGeometryFaults(page, geometry) {
  const cases = [
    ['.hub-scope-channel-row.hub-part-name', 'transform', 'translateX(500px)', 'escaped channel part'],
    ['.hub-scope-space-members.hub-part-row[data-has-role-chips]', 'height', '80px', 'member empty band'],
    ['.hub-scope-space-members.hub-part-role-chips', 'transform', 'translateY(-10px)', 'role baseline'],
    ['.hub-scope-space-members.hub-part-tools', 'transform', 'translateX(-50px)', 'tools cover roles'],
    ['.call-surface,.hub-scope-voice-stage.hub-part-tiles',
      'transform', 'translateY(220px)', 'tile under controls'],
    ['.hub-scope-voice-panel.hub-part-controls', 'grid-template-columns', '1fr', 'voice footer wrapped'],
    ['.hub-scope-voice-panel.hub-part-state', 'text-overflow', 'clip', 'hard-clipped voice title'],
    ['#hub-shell-context-overlay', 'border-inline-start-width', '0px', 'missing context edge'],
    ['.mobile-dock .hub-scope-switcher.hub-part-root', 'margin-bottom', '-40px', 'phone rail overlaps action'],
  ];
  const detected = [];
  for (const [selector, property, value, issue] of cases) {
    const node = page.locator(selector).first();
    if (!await node.count() || !await node.isVisible()) continue;
    const bounds = await node.boundingBox();
    const viewport = page.viewportSize();
    if (!bounds || bounds.y >= viewport.height || bounds.y + bounds.height <= 0) continue;
    const old = await node.getAttribute('style');
    try {
      if (issue === 'hard-clipped voice title') await node.evaluate(element => {
        element.style.width = '20px'; element.style.maxWidth = '20px';
      });
      if (issue === 'voice footer wrapped') await node.evaluate(element =>
        element.style.setProperty('grid-auto-flow', 'row', 'important'));
      if (issue === 'tile under controls') await node.evaluate(element => {
        const foot = document.querySelector(
          '.hub-scope-voice-stage.hub-part-foot,.call-stage-handle');
        const delta = foot.getBoundingClientRect().top - element.getBoundingClientRect().bottom + 30;
        element.style.setProperty('transform', `translateY(${delta}px)`, 'important');
      });
      else await node.evaluate((element, [key, val]) => element.style.setProperty(key, val, 'important'),
        [property, value]);
      if ((await page.evaluate(geometry)).issues.includes(issue)) detected.push(issue);
      else throw new Error(`Geometry missed injected fault: ${issue}`);
    } finally {
      await node.evaluate((element, style) => style === null ? element.removeAttribute('style') :
        element.setAttribute('style', style), old);
    }
  }
  return detected;
}

export async function settle(page) {
  await page.waitForFunction(() => window.__HUB_PREVIEW__?.ready);
  await page.evaluate(() => window.__HUB_PREVIEW__.ready);
  await page.waitForFunction(async () => {
    const { packKitsStore } = await import("/src/shared/theme/packRegistry.ts");
    return !!packKitsStore.getState().decor.terminal;
  });
  await page.evaluate(() => document.fonts.ready);
  await page.evaluate(() => window.__HUB_PREVIEW__.backend.tick());
  await page.waitForTimeout(700);
  await page.evaluate(() => window.__FID__?.settleMedia());
}
