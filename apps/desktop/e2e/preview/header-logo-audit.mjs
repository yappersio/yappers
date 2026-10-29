/** Painted SVG bounds in CSS pixels, including strokes, rather than the padded viewBox. */
export function collectHeaderLogo() {
  const svg = document.querySelector('header[data-region="banner"] [data-scope="brand-bird"]');
  if (!svg) return { marks: [], issues: [{ kind: 'logo-missing' }] };
  const rect = node => node.getBoundingClientRect().toJSON();
  const shell = svg.closest('[data-scope="shell"][data-part="root"]');
  const scale = shell.getBoundingClientRect().width / shell.clientWidth;
  let frame = svg;
  // Plain marks use their SVG viewport; painted circles/tiles use their actual frame.
  for (let node = svg.parentElement; node; node = node.parentElement) {
    const css = getComputedStyle(node);
    const painted = css.backgroundColor !== 'rgba(0, 0, 0, 0)' || css.backgroundImage !== 'none' ||
      parseFloat(css.borderTopWidth) > 0 && css.borderTopColor !== 'rgba(0, 0, 0, 0)';
    if (painted || node.matches('[data-scope="wordmark"][data-part="mark"]')) frame = node;
    if (node.matches('[data-scope="shell"][data-part="wordmark"]')) break;
  }
  const boxes = [];
  const shapes = '.hub-logo-bird path,.hub-logo-bird rect,.hub-logo-bird circle';
  for (const node of svg.querySelectorAll(shapes)) {
    if (!node.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
    const css = getComputedStyle(node);
    if (css.fill === 'none' && css.stroke === 'none') continue;
    const b = node.getBBox(), stroke = css.stroke === 'none' ? 0 : parseFloat(css.strokeWidth) / 2;
    const matrix = node.getScreenCTM();
    const points = [[b.x - stroke, b.y - stroke], [b.x + b.width + stroke, b.y - stroke],
      [b.x - stroke, b.y + b.height + stroke], [b.x + b.width + stroke, b.y + b.height + stroke]]
      .map(([x, y]) => new DOMPoint(x, y).matrixTransform(matrix));
    boxes.push({ left: Math.min(...points.map(p => p.x)), right: Math.max(...points.map(p => p.x)),
      top: Math.min(...points.map(p => p.y)), bottom: Math.max(...points.map(p => p.y)) });
  }
  if (!boxes.length) return { marks: [], issues: [{ kind: 'logo-no-paint' }] };
  const paint = { left: Math.min(...boxes.map(b => b.left)),
    right: Math.max(...boxes.map(b => b.right)), top: Math.min(...boxes.map(b => b.top)),
    bottom: Math.max(...boxes.map(b => b.bottom)) };
  const container = rect(frame), viewport = rect(svg);
  const dx = (paint.left + paint.right - container.left - container.right) / 2 / scale;
  const dy = (paint.top + paint.bottom - container.top - container.bottom) / 2 / scale;
  const mark = { paint, container, viewport, dx, dy, viewBox: svg.getAttribute('viewBox') };
  return { marks: [mark], issues: Math.abs(dx) > 1 || Math.abs(dy) > 1
    ? [{ kind: 'logo-off-centre', ...mark }] : [] };
}
