/** Header paint, row geometry, readable glyphs, the measured fit and the rounded stage corner. */
export async function collectHeaderIntegrity() {
  // The product's own probe, checked below against what the page really renders.
  const { readNavWidths } = await import('/src/app/shell/useHorizontalNavFit.ts');
  const { getThemePack } = await import('/src/shared/theme/packRegistry.ts');
  const { appliedAppearanceStore } = await import('/src/shared/theme/applyAppearance.ts');
  const header = document.querySelector('header[data-region="banner"]');
  const issues = [], clusters = [], glyphs = [], alignment = [], fit = [], context = [];
  const shell = header.closest('[data-scope="shell"][data-part="root"]');
  const scale = shell.getBoundingClientRect().width / shell.clientWidth;
  const rect = node => node.getBoundingClientRect().toJSON();
  const painted = node => node && node.checkVisibility({
    opacityProperty: true, visibilityProperty: true,
  }) && rect(node).width > .5 && rect(node).height > .5;
  const centre = b => (b.top + b.bottom) / 2 / scale;
  const overlap = (a, b) => Math.min(a.right, b.right) - Math.max(a.left, b.left) > .5 &&
    Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > .5;
  const num = value => parseFloat(value) || 0;
  const chrome = node => {
    const css = getComputedStyle(node);
    return num(css.paddingLeft) + num(css.paddingRight) +
      num(css.borderLeftWidth) + num(css.borderRightWidth);
  };
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = 1;
  const ctx = canvas.getContext('2d');
  const rgba = colour => {
    ctx.clearRect(0, 0, 1, 1); ctx.fillStyle = colour; ctx.fillRect(0, 0, 1, 1);
    return [...ctx.getImageData(0, 0, 1, 1).data].map((v, i) => i === 3 ? v / 255 : v);
  };
  const blend = (top, bottom) => top.slice(0, 3)
    .map((v, i) => v * top[3] + bottom[i] * (1 - top[3]));
  const luminance = rgb => rgb.map(v => v / 255).map(v =>
    v <= .04045 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4)
    .reduce((sum, v, i) => sum + v * [.2126, .7152, .0722][i], 0);
  const contrast = node => {
    const path = []; let current = node;
    while (current) { path.unshift(getComputedStyle(current)); current = current.parentElement; }
    const base = getComputedStyle(shell).getPropertyValue('--hub-bg-window').trim();
    const bg = path.reduce((bg, css) => blend(rgba(css.backgroundColor), bg), rgba(base || '#fff'));
    const ink = rgba(getComputedStyle(node).color);
    ink[3] *= path.reduce((opacity, css) => opacity * parseFloat(css.opacity), 1);
    const fg = blend(ink, bg);
    const a = luminance(fg), b = luminance(bg);
    return (Math.max(a, b) + .05) / (Math.min(a, b) + .05);
  };
  const framed = node => {
    const css = getComputedStyle(node);
    return css.backgroundColor !== 'rgba(0, 0, 0, 0)' || css.boxShadow !== 'none' ||
      num(css.borderTopWidth) > 0 && css.borderTopColor !== 'rgba(0, 0, 0, 0)';
  };
  for (const node of document.querySelectorAll(
    '[data-fit-hidden], [data-fit-probe], [data-sign-measure]')) {
    if (painted(node) || [...node.querySelectorAll('*')].some(painted)) {
      issues.push({ kind: 'hidden-nav-paints', destination: node.dataset.destination });
    }
  }
  // One height and one centre line for every control cluster, the brand's framed ones included.
  const search = header.querySelector('[data-shell-part="search"]');
  const row = { height: rect(search).height / scale, centre: centre(rect(search)) };
  const brand = [...header.querySelectorAll('[data-header-cluster="left"] :is(' +
    '[data-shell-part="drawer-toggle"], [data-scope="shell"][data-part="wordmark"])')]
    .filter(framed);
  for (const node of [...brand, ...header.querySelectorAll([
    '[data-region="sysnav"][data-fit-axis="horizontal"]',
    '[data-scope="window-controls"][data-part="root"]',
    '[data-scope="voice-chip"][data-part="root"]',
    '[data-scope="status-pill"][data-part="root"]',
    '[data-presentation="empty"] [data-switcher-item]',
  ].join(','))].filter(node => painted(node) && rect(node).top < rect(header).bottom)) {
    const box = rect(node);
    const record = { scope: node.dataset.scope || node.dataset.shellPart,
      height: box.height / scale, centre: centre(box), row };
    clusters.push(record);
    if (Math.abs(record.height - row.height) > 1 || Math.abs(record.centre - row.centre) > 1) {
      issues.push({ kind: 'header-cluster-size', ...record });
    }
  }
  function checkControl(nav, control) {
    const svg = control.querySelector('[data-part="icon"] svg');
    const name = control.querySelector('[data-scope="sysnav"][data-part="label"]');
    const badge = control.querySelector('[data-scope="badge"][data-part="root"]');
    const label = control.getAttribute('aria-label');
    const icons = nav.dataset.navMode === 'icons';
    if (svg && painted(svg)) {
      const box = rect(svg), record = { label, width: box.width / scale,
        height: box.height / scale, contrast: contrast(svg) };
      glyphs.push(record);
      if (record.width < 17.99 || record.height < 17.99 || record.contrast < 3) {
        issues.push({ kind: 'nav-icon-legibility', ...record });
      }
    }
    if (icons && !['none', 'normal', '""', "''"]
      .includes(getComputedStyle(control, '::before').content)) {
      issues.push({ kind: 'mixed-nav-mode', mode: 'icons', label, part: 'before' });
    }
    if (icons ? painted(name) : name && !painted(name)) {
      issues.push({ kind: 'mixed-nav-mode', mode: nav.dataset.navMode, label });
    }
    if (painted(name)) {
      const range = document.createRange(); range.selectNodeContents(name);
      const ink = range.getBoundingClientRect(), box = rect(control);
      if (ink.width > rect(name).width + .5 ||
        ink.left < box.left - .5 || ink.right > box.right + .5) {
        issues.push({ kind: 'nav-label-clipped', label, ink: ink.toJSON(), box });
      }
    }
    // Named rows keep icon, name and count apart on one centre line; an icon wears its count
    // on the glyph's top-end corner.
    const parts = [svg, name, icons ? null : badge].filter(painted);
    for (let i = 0; i < parts.length; i++) for (const part of parts.slice(i + 1)) {
      if (overlap(rect(parts[i]), rect(part))) issues.push({ kind: 'nav-parts-intersect', label });
    }
    if (!svg || !painted(badge) && !painted(name)) return;
    const g = rect(svg);
    if (icons && painted(badge)) {
      const b = rect(badge);
      const corner = getComputedStyle(control).direction === 'rtl' ? g.left : g.right;
      const offset = { x: ((b.left + b.right) / 2 - corner) / scale,
        y: ((b.top + b.bottom) / 2 - g.top) / scale };
      alignment.push({ label, part: 'corner', offset });
      if (Math.hypot(offset.x, offset.y) > 3) {
        issues.push({ kind: 'badge-off-corner', label, offset });
      }
    }
    if (!icons) for (const part of [name, badge].filter(painted)) {
      const offset = Math.abs(centre(rect(part)) - centre(g));
      alignment.push({ label, part: part.dataset.scope || 'name', offset });
      if (offset > 1) issues.push({ kind: 'nav-centre-line', label, offset });
    }
  }
  // The dock rendered in place at the floor the product wrote, in its narrowest whole state
  // (icons, one Space, actions closed): how far its content really reaches.
  const frames = () => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
  async function dockCompactExtent(dock, floor) {
    const saved = [];
    const set = (node, name, value) => {
      saved.push([node, name, node.getAttribute(name)]);
      if (value === null) node.removeAttribute(name); else node.setAttribute(name, value);
    };
    set(dock, 'data-density', 'icons');
    set(dock, 'data-actions-open', null);
    set(dock, 'style', `${dock.getAttribute('style') ?? ''};flex:none;min-inline-size:0;` +
      `inline-size:${floor}px`);
    const scroller = dock.querySelector('[data-scroller]');
    const [entry, ...rest] = scroller?.querySelectorAll(':scope > [data-part="entry"]') ?? [];
    for (const node of rest) set(node, 'style', `${node.getAttribute('style') ?? ''};display:none`);
    await frames();
    const d = rect(dock), css = getComputedStyle(dock);
    const parts = [entry, ...dock.children].filter(n => n && painted(n));
    const reach = Math.max(d.left, ...parts.map(n => rect(n).right));
    const extent = (reach - d.left) / scale + num(css.paddingRight) + num(css.borderRightWidth);
    const whole = !entry || rect(entry).left >= rect(scroller).left - .5 &&
      rect(entry).right <= rect(scroller).right + .5;
    for (const [node, name, value] of saved.reverse()) {
      if (value === null) node.removeAttribute(name); else node.setAttribute(name, value);
    }
    await frames();
    return { extent, whole };
  }
  async function checkFit(nav) {
    if (!painted(nav)) issues.push({ kind: 'nav-not-painted' });
    const list = nav.querySelector('[data-part="list"]');
    const gap = num(getComputedStyle(list).columnGap);
    const probe = readNavWidths(nav, scale);
    const live = [...nav.querySelectorAll('[data-destination]:not([data-fit-hidden])')]
      .filter(entry => getComputedStyle(entry).display !== 'none');
    for (const entry of live) {
      const id = entry.dataset.destination;
      const width = rect(entry).width / scale;
      const expected = id === 'overflow' ? probe.trigger
        : probe[nav.dataset.navMode === 'icons' ? 'icons' : 'labels'].find(i => i.id === id)?.width;
      if (expected === undefined || Math.abs(width - expected) > .5) {
        issues.push({ kind: 'probe-width-mismatch', id, width, expected });
      }
    }
    const dock = header.querySelector('[data-region="switcher"]');
    const docked = dock && !['absolute', 'fixed'].includes(getComputedStyle(dock).position);
    const floor = docked ? num(dock.style.minInlineSize) : 0;
    const { extent: compact, whole } = docked ? await dockCompactExtent(dock, floor)
      : { extent: 0, whole: true };
    if (docked) {
      fit.push({ kind: 'dock-floor', floor, compact, whole });
      if (Math.abs(floor - compact) > .5 || !whole) {
        issues.push({ kind: 'dock-floor-mismatch', floor, compact, whole });
      }
    }
    // Room the row could take: its own, the free middle, and what the dock holds over its real
    // compact content (not over the floor the product wrote).
    const group = nav.closest('[data-header-nav]');
    let budget = rect(nav).width / scale - chrome(nav) - chrome(list) +
      num(getComputedStyle(group).marginInlineStart) +
      (docked ? Math.max(0, rect(dock).width / scale - compact) : 0);
    const total = items => items.reduce((sum, item) => sum + item.width, 0) +
      Math.max(0, items.length - 1) * gap;
    // A names-first pack reserves all names, then all icons, before nav labels, keeping every
    // nav icon. Measure that content in place, independently of the product's floor probe.
    if (docked && dock.querySelector('[data-scroller]') && getThemePack(appliedAppearanceStore.getState().effective.experience)
      .headerDockPriority === 'names') {
      const density = dock.dataset.density;
      const scroller = dock.querySelector('[data-scroller]');
      const entries = [...scroller.children];
      const actions = dock.querySelector('[data-part="actions"]');
      const extent = mode => {
        dock.dataset.density = mode;
        return chrome(dock) + chrome(scroller) +
          entries.reduce((sum, node) => sum + rect(node).width / scale, 0) +
          Math.max(0, entries.length - 1) * num(getComputedStyle(scroller).columnGap) +
          (actions ? rect(actions).width / scale + num(getComputedStyle(dock).columnGap) : 0);
      };
      const named = extent('names'), icons = extent('icons');
      if (density === undefined) delete dock.dataset.density; else dock.dataset.density = density;
      const room = budget - total(probe.icons) + .01;
      const reserved = named - compact <= room ? named : icons - compact <= room ? icons : compact;
      budget -= Math.max(0, reserved - compact);
    }
    const hiddenIds = [...nav.querySelectorAll('[data-fit-hidden]')]
      .map(n => n.dataset.destination).filter(id => id !== 'overflow');
    const hidden = probe.icons.filter(n => hiddenIds.includes(n.id));
    const shown = probe.icons.filter(n => !hiddenIds.includes(n.id));
    const record = { budget, labelled: total(probe.labels), icons: total(probe.icons),
      hidden: hiddenIds, mode: nav.dataset.navMode };
    fit.push(record);
    if (hidden.length && (record.labelled <= budget + .1 || record.icons <= budget + .1)) {
      issues.push({ kind: 'premature-nav-overflow', ...record });
    }
    // Relay with its tab labels off keeps the row to icons at every width.
    const { experience, relayLabels } = appliedAppearanceStore.getState().effective;
    const iconsChosen = experience === 'relay' && relayLabels === 'off';
    if (iconsChosen && nav.dataset.navMode !== 'icons') {
      issues.push({ kind: 'relay-labels-ignored', ...record });
    }
    if (nav.dataset.navMode === 'icons' && !iconsChosen && record.labelled <= budget + .1) {
      issues.push({ kind: 'premature-nav-icons', ...record });
    }
    for (const item of hidden) {
      const remaining = hidden.filter(n => n !== item);
      const candidate = total([...shown, item]) + (remaining.length ? gap + probe.trigger : 0);
      if (candidate <= budget + .1) {
        issues.push({ kind: 'nav-hides-fitting-item', ...record, item: item.id, candidate });
      }
    }
    const searchGap = (rect(search).left - rect(nav).right) / scale;
    const wanted = num(getComputedStyle(header).getPropertyValue('--hub-header-gap'));
    if (Math.abs(searchGap - wanted) > 2) {
      issues.push({ kind: 'nav-search-gap', searchGap, wanted });
    }
  }
  for (const nav of header.querySelectorAll('[data-region="sysnav"]')) {
    const controls = [...nav.querySelectorAll('a[href],button')].filter(painted);
    for (let i = 0; i < controls.length; i++) for (const other of controls.slice(i + 1)) {
      if (overlap(rect(controls[i]), rect(other))) issues.push({ kind: 'nav-controls-intersect',
        a: controls[i].getAttribute('aria-label'), b: other.getAttribute('aria-label') });
    }
    controls.forEach(control => checkControl(nav, control));
    if (nav.dataset.fitAxis === 'horizontal') await checkFit(nav);
  }
  for (const toggle of document.querySelectorAll('[data-shell-part="context-toggle"]')) {
    if (!painted(toggle)) continue;
    const stage = toggle.closest('[data-region="stage"]'), svg = toggle.querySelector('svg');
    const icon = rect(svg);
    const hero = stage.querySelector('[data-scope="home-hero"][data-part="root"]');
    const panels = [stage];
    if (painted(hero) && overlap(icon, rect(hero)) &&
      num(getComputedStyle(hero).borderTopRightRadius) > 0) panels.push(hero);
    for (const panel of panels) {
      const p = rect(panel), css = getComputedStyle(panel);
      const radius = num(css.borderTopRightRadius) * scale;
      const measure = document.createElement('span');
      measure.style.cssText = 'position:fixed;visibility:hidden;opacity:0;padding:0;border:0';
      measure.style.width = css.getPropertyValue('--hub-cut-tr').trim() || '0px';
      document.body.append(measure);
      const cut = rect(measure).width * scale; measure.remove();
      context.push({ icon, panel: p, radius: radius / scale, cut: cut / scale });
      const right = p.right - num(css.borderRightWidth) * scale;
      const top = p.top + num(css.borderTopWidth) * scale;
      const corners = [[icon.left, icon.top], [icon.right, icon.top],
        [icon.right, icon.bottom], [icon.left, icon.bottom]];
      if (corners.some(([x, y]) => x < p.left || x > right || y < top || y > p.bottom ||
        right - x + y - top < cut || x > right - radius && y < top + radius &&
        (x - right + radius) ** 2 + (y - top - radius) ** 2 > radius ** 2)) {
        issues.push({ kind: 'context-toggle-corner', icon, panel: p, radius: radius / scale });
      }
    }
  }
  return { clusters, glyphs, alignment, fit, context, issues };
}
