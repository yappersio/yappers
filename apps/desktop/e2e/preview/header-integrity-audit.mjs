/** Header paint, row geometry, readable glyphs and the rounded stage corner. */
export function collectHeaderIntegrity() {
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
  const hiddenParts = '[data-fit-hidden], [data-nav-measure], [data-sign-measure]';
  for (const node of document.querySelectorAll(hiddenParts)) {
    if (painted(node) || [...node.querySelectorAll('*')].some(painted)) {
      issues.push({ kind: 'hidden-nav-paints', destination: node.dataset.destination });
    }
  }
  const token = parseFloat(getComputedStyle(header).getPropertyValue('--hub-header-control-h'));
  const clusterNodes = [...header.querySelectorAll([
    '[data-region="sysnav"][data-fit-axis="horizontal"]', '[data-shell-part="search"]',
    '[data-scope="window-controls"][data-part="root"]',
    '[data-scope="voice-chip"][data-part="root"]',
    '[data-scope="status-pill"][data-part="root"]', '[data-empty-dock] [data-switcher-item]',
  ].join(','))].filter(painted).filter(node => {
    const box = rect(node), h = rect(header);
    return box.top < h.bottom && box.bottom > h.top;
  });
  const search = header.querySelector('[data-shell-part="search"]');
  const rowCentre = centre(rect(search));
  for (const node of clusterNodes) {
    const box = rect(node), record = { scope: node.dataset.scope, height: box.height / scale,
      centre: centre(box), token };
    clusters.push(record);
    if (Math.abs(record.height - token) > 1 || Math.abs(record.centre - rowCentre) > 1) {
      issues.push({ kind: 'header-cluster-size', ...record, rowCentre });
    }
  }
  function checkControl(nav, control) {
    const svg = control.querySelector('[data-part="icon"] svg');
    const name = control.querySelector('[data-nav-name], [data-scope="sysnav"][data-part="label"]');
    const badge = control.querySelector('[data-scope="badge"][data-part="root"]');
    const label = control.getAttribute('aria-label');
    if (svg && painted(svg)) {
      const box = rect(svg), record = { label, width: box.width / scale,
        height: box.height / scale, contrast: contrast(svg) };
      glyphs.push(record);
      if (record.width < 17.99 || record.height < 17.99 || record.contrast < 3) {
        issues.push({ kind: 'nav-icon-legibility', ...record });
      }
    }
    if (nav.dataset.navMode === 'icons' &&
      !['none', 'normal', '""', "''"].includes(getComputedStyle(control, '::before').content)) {
      issues.push({ kind: 'mixed-nav-mode', mode: 'icons', label, part: 'before' });
    }
    if (nav.dataset.navMode === 'icons' && painted(name)) {
      issues.push({ kind: 'mixed-nav-mode', mode: nav.dataset.navMode, label });
    }
    if (nav.dataset.navMode === 'labels' && name && !painted(name)) {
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
    const parts = [svg, name, badge].filter(painted);
    for (let i = 0; i < parts.length; i++) for (const part of parts.slice(i + 1)) {
      if (overlap(rect(parts[i]), rect(part))) issues.push({ kind: 'nav-parts-intersect', label });
    }
    if (svg) for (const part of [name, badge].filter(painted)) {
      const offset = Math.abs(centre(rect(part)) - centre(rect(svg)));
      alignment.push({ label, part: part.dataset.scope || 'name', offset });
      if (offset > 1) issues.push({ kind: 'nav-centre-line', label, offset });
    }
  }
  function measuredWidths(nav) {
    const probe = nav.cloneNode(true);
    probe.inert = true;
    probe.setAttribute('aria-hidden', 'true');
    probe.dataset.navMeasure = '';
    probe.style.cssText = 'position:fixed;inset:0 auto auto 0;inline-size:max-content;' +
      'visibility:hidden;opacity:0;pointer-events:none';
    probe.querySelectorAll('[id]').forEach(n => n.removeAttribute('id'));
    probe.querySelectorAll('[data-fit-hidden]').forEach(n => {
      n.removeAttribute('data-fit-hidden'); n.removeAttribute('aria-hidden');
      n.inert = false; n.style.removeProperty('display');
    });
    nav.after(probe);
    const widths = mode => {
      probe.dataset.navMode = mode;
      for (const n of probe.querySelectorAll('[data-nav-count]')) {
        const text = n.querySelector('[data-scope="badge"][data-part="label"]');
        if (text) text.textContent = mode === 'icons' && n.dataset.navCount.length > 1
          ? '9+' : n.dataset.navCount;
      }
      return [...probe.querySelectorAll('[data-destination]')].filter(n =>
        n.dataset.destination !== 'overflow' && getComputedStyle(n).display !== 'none')
        .map(n => ({ id: n.dataset.destination, width: rect(n).width / scale }));
    };
    const labelled = widths('labels'), icons = widths('icons');
    const trigger = rect(probe.querySelector('[data-destination="overflow"] button')).width / scale;
    probe.remove();
    return { labelled, icons, trigger };
  }
  function checkFit(nav) {
    if (!nav.hasAttribute('data-fit-ready')) issues.push({ kind: 'nav-not-ready' });
    if (!painted(nav)) issues.push({ kind: 'nav-not-painted' });
    const num = value => parseFloat(value) || 0;
    const chrome = node => {
      const css = getComputedStyle(node);
      return num(css.paddingLeft) + num(css.paddingRight) +
        num(css.borderLeftWidth) + num(css.borderRightWidth);
    };
    const dock = header.querySelector('[data-region="switcher"]');
    const yieldWidth = dock && !['absolute', 'fixed'].includes(getComputedStyle(dock).position)
      ? Math.max(0, rect(dock).width / scale -
        num(getComputedStyle(dock).getPropertyValue('--hub-header-dock-min'))) : 0;
    const group = nav.closest('[data-header-nav]');
    const list = nav.querySelector('[data-part="list"]');
    const budget = rect(nav).width / scale + yieldWidth +
      num(getComputedStyle(group).marginInlineStart) - chrome(nav) - chrome(list);
    const itemGap = num(getComputedStyle(list).columnGap);
    const { labelled, icons, trigger } = measuredWidths(nav);
    const total = items => items.reduce((sum, item) => sum + item.width, 0) +
      Math.max(0, items.length - 1) * itemGap;
    const actualHidden = [...nav.querySelectorAll('[data-fit-hidden]')]
      .filter(n => n.dataset.destination !== 'overflow').map(n => n.dataset.destination);
    const hidden = icons.filter(n => actualHidden.includes(n.id));
    const shown = icons.filter(n => !actualHidden.includes(n.id));
    const record = { budget, labelled: total(labelled), icons: total(icons), hidden: actualHidden };
    fit.push(record);
    if (hidden.length && (record.labelled <= budget + .1 || record.icons <= budget + .1)) {
      issues.push({ kind: 'premature-nav-overflow', ...record });
    }
    if (nav.dataset.navMode === 'icons' && record.labelled <= budget + .1) {
      issues.push({ kind: 'premature-nav-icons', ...record });
    }
    for (const item of hidden) {
      const remaining = hidden.filter(n => n !== item);
      const candidate = total([...shown, item]) + (remaining.length
        ? itemGap + trigger : 0);
      if (candidate <= budget + .1) {
        issues.push({ kind: 'nav-hides-fitting-item', ...record, item: item.id, candidate });
      }
    }
    const gap = (rect(search).left - rect(nav).right) / scale;
    const wanted = parseFloat(getComputedStyle(header).getPropertyValue('--hub-header-gap'));
    if (Math.abs(gap - wanted) > 2) issues.push({ kind: 'nav-search-gap', gap, wanted });
  }
  for (const nav of header.querySelectorAll('[data-region="sysnav"]')) {
    const controls = [...nav.querySelectorAll('a[href],button')].filter(painted);
    for (let i = 0; i < controls.length; i++) for (const other of controls.slice(i + 1)) {
      if (overlap(rect(controls[i]), rect(other))) issues.push({ kind: 'nav-controls-intersect',
        a: controls[i].getAttribute('aria-label'), b: other.getAttribute('aria-label') });
    }
    controls.forEach(control => checkControl(nav, control));
    if (nav.dataset.fitAxis === 'horizontal') checkFit(nav);
  }
  for (const toggle of document.querySelectorAll('[data-shell-part="context-toggle"]')) {
    if (!painted(toggle)) continue;
    const stage = toggle.closest('[data-region="stage"]'), svg = toggle.querySelector('svg');
    const icon = rect(svg);
    const hero = stage.querySelector('[data-scope="home-hero"][data-part="root"]');
    const panels = [stage];
    if (painted(hero) && overlap(icon, rect(hero)) &&
      parseFloat(getComputedStyle(hero).borderTopRightRadius) > 0) panels.push(hero);
    for (const panel of panels) {
      const p = rect(panel), css = getComputedStyle(panel);
      const radius = parseFloat(css.borderTopRightRadius) * scale;
      const measure = document.createElement('span');
      measure.style.cssText = 'position:fixed;visibility:hidden;opacity:0;padding:0;border:0';
      measure.style.width = css.getPropertyValue('--hub-cut-tr').trim() || '0px';
      document.body.append(measure);
      const cut = rect(measure).width * scale; measure.remove();
      context.push({ icon, panel: p, radius: radius / scale, cut: cut / scale });
      const right = p.right - (parseFloat(css.borderRightWidth) || 0) * scale;
      const top = p.top + (parseFloat(css.borderTopWidth) || 0) * scale;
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
