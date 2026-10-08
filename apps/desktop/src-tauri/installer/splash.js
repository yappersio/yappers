// Loaded only into the main window on the first launch after this install/update.
// Adopted CSS is scoped to the introduction and does not loosen the app's CSP.
let ready = false;
let visible = false;
let shown = false;
function show() {
  if (!ready || !visible || shown) return;
  shown = true;
  window.removeEventListener('yappers-main-visible', onVisible);
  if (matchMedia('(prefers-reduced-motion: reduce)').matches || document.documentElement.dataset.hubMotion === 'reduced') return;
  const previousFocus = document.activeElement;
  const host = document.createElement('div');
  host.dataset.yappersInstallIntro = '';
  const shadow = host.attachShadow({ mode: 'open' });
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(CSS);
  shadow.adoptedStyleSheets = [sheet];
  const button = document.createElement('button');
  button.type = 'button';
  button.setAttribute('aria-label', 'Skip Yappers introduction');
  const mark = document.createElement('span');
  mark.className = 'mark';
  mark.innerHTML = SVG;
  const svg = mark.firstElementChild;
  svg.classList.add('ym-look-sky-dark', 'is-notify');
  const name = document.createElement('span');
  name.className = 'name';
  name.textContent = 'Yappers';
  button.append(mark, name);
  shadow.append(button);
  document.body.append(host);
  let timer;
  const dismiss = () => {
    clearTimeout(timer);
    button.removeEventListener('click', dismiss);
    button.removeEventListener('keydown', onKey);
    host.remove();
    if (previousFocus instanceof HTMLElement && previousFocus.isConnected) previousFocus.focus({ preventScroll: true });
  };
  const onKey = event => { if (event.key === 'Escape') dismiss(); };
  button.addEventListener('click', dismiss);
  button.addEventListener('keydown', onKey);
  button.focus({ preventScroll: true });
  timer = setTimeout(dismiss, 1500);
}
function onVisible() { visible = true; show(); }
window.addEventListener('yappers-main-visible', onVisible);
if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', () => { ready = true; show(); }, { once: true });
else { ready = true; show(); }
